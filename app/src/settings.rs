use crate::catalog::small_button;
use crate::host::Host;
use crate::input::{InputEvent, TextInput};
use crate::store::{DohProvider, Store, SyncStatus};
use crate::{fonts, heading, u};
use gpui::{
    AppContext, Bounds, Context, DispatchPhase, Div, Entity, FontWeight, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, RenderImage, SharedString, Stateful, StatefulInteractiveElement, Styled,
    TouchDragEvent, TouchPhase, Window, canvas, div, img, prelude::FluentBuilder, relative, rgb,
    uniform_list,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

const OK: u32 = 0x6FBF73;
const BUSY: u32 = 0xC9A24B;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Appearance,
    Reading,
    Library,
    Services,
    Advanced,
}

struct Renaming {
    order: i64,
    input: Entity<TextInput>,
    before: Option<gpui::FocusHandle>,
    _subs: [gpui::Subscription; 2],
}

pub struct Settings {
    store: Entity<Store>,
    host: Arc<Host>,
    tab: SettingsTab,
    search: Entity<TextInput>,
    /// Shows "Cleared" on the button until the next visit.
    covers_cleared: bool,
    pages_cleared: bool,
    cookies_cleared: bool,
    sync_host: Entity<TextInput>,
    sync_key: Entity<TextInput>,
    solver: Entity<TextInput>,
    solver_status: String,
    solver_testing: bool,
    torrserver_port: Entity<TextInput>,
    torrserver_status: String,
    torrserver_busy: bool,
    torrserver_running: bool,
    torrserver_managed: bool,
    torrserver_installed: bool,
    user_agent: Entity<TextInput>,
    doh_url: Entity<TextInput>,
    doh_bootstrap: Entity<TextInput>,
    export_dir: Entity<TextInput>,
    network_note: String,
    maintenance_note: String,
    logs_open: bool,
    log_note: String,
    new_category: Entity<TextInput>,
    renaming: Option<Renaming>,
    /// The tracker waiting on the browser, and what the last sign-in said.
    signing_in: Option<i64>,
    track_note: String,
    /// The username and password tracker whose sign-in form is open.
    login_open: Option<i64>,
    login_user: Entity<TextInput>,
    login_pass: Entity<TextInput>,
    /// What the last export or import said.
    backup_note: String,
    font_open: Option<usize>,
    font_files: Vec<String>,
    font_matches: Vec<&'static str>,
    font_search: Entity<TextInput>,
    downloading: Vec<&'static str>,
    font_failed: Option<(&'static str, String)>,
    slider_drag: Rc<Cell<Option<&'static str>>>,
    last_preset: &'static str,
    custom_hex: [Entity<TextInput>; 4],
    custom_hex_synced: [String; 4],
    custom_wheel_open: Option<usize>,
    custom_wheel_hsv: [(f32, f32, f32); 4],
    wheel_drag: Rc<Cell<Option<usize>>>,
    last_sys_dark: bool,
    bg_units_written: bool,
    bg_timer_enabled: Option<bool>,
    bg_service_note: String,
    scroll: gpui::ScrollHandle,
    font_scroll: gpui::UniformListScrollHandle,
}

impl Settings {
    pub fn new(store: Entity<Store>, host: Arc<Host>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        let plain = |placeholder: &str, text: &str, cx: &mut Context<Self>| {
            let (placeholder, text) = (placeholder.to_string(), text.to_string());
            cx.new(|cx| {
                let mut t = TextInput::new(placeholder, cx);
                t.text = text;
                t.icon = false;
                t
            })
        };
        let field = |placeholder: &str, text: &str, cx: &mut Context<Self>| {
            let input = plain(placeholder, text, cx);
            cx.subscribe(&input, |this, _, _: &InputEvent, cx| this.sync_now(cx))
                .detach();
            input
        };
        let cfg = store.read(cx).sync_config().clone();
        let sync_host = field("http://192.168.0.3:8282", &cfg.host, cx);
        let sync_key = field("Enter API key", &cfg.key, cx);
        sync_key.update(cx, |i, _| i.secret = true);
        let url = store.read(cx).solver_url().to_string();
        let solver = plain("Optional, e.g. http://192.168.0.5:8191", &url, cx);
        // The field has no change event, so save it whenever it redraws.
        cx.observe(&solver, |this, input, cx| {
            if input.read(cx).is_composing() {
                return;
            }
            let url = input.read(cx).text.clone();
            this.store.update(cx, |s, cx| s.set_solver_url(&url, cx));
        })
        .detach();
        let (
            ua_text,
            doh_url_text,
            doh_boot_text,
            export_dir_text,
            init_app_theme,
            init_custom_theme,
            init_ts_port,
        ) = {
            let p = store.read(cx).prefs();
            (
                p.custom_user_agent.clone(),
                p.doh_custom_url.clone(),
                p.doh_bootstrap.clone(),
                p.export_dir.clone(),
                p.app_theme.clone(),
                p.custom_theme.clone(),
                p.torrserver_port,
            )
        };
        let torrserver_port = plain("8090", &init_ts_port.to_string(), cx);
        cx.observe(&torrserver_port, |this, input, cx| {
            if input.read(cx).is_composing() {
                return;
            }
            if let Ok(port) = input.read(cx).text.trim().parse::<u16>()
                && (1024..=65535).contains(&port)
                && this.store.read(cx).prefs().torrserver_port != port
            {
                this.store
                    .update(cx, |s, cx| s.edit_prefs(cx, |p| p.torrserver_port = port));
                crate::torrserver::set_port(port);
            }
        })
        .detach();
        let user_agent = plain("Default (Chrome desktop)", &ua_text, cx);
        let doh_url = plain("https://dns.example/dns-query", &doh_url_text, cx);
        let doh_bootstrap = plain("Bootstrap IPs, e.g. 1.1.1.1, 1.0.0.1", &doh_boot_text, cx);
        for input in [&user_agent, &doh_url, &doh_bootstrap] {
            cx.subscribe(input, |this, _, _: &InputEvent, cx| {
                this.apply_network_config(cx)
            })
            .detach();
        }
        let export_dir = plain(
            &crate::store::default_export_dir().display().to_string(),
            &export_dir_text,
            cx,
        );
        cx.observe(&export_dir, |this, input, cx| {
            let next = input.read(cx).text.trim().to_string();
            if this.store.read(cx).prefs().export_dir != next {
                this.store
                    .update(cx, |s, cx| s.edit_prefs(cx, |p| p.export_dir = next));
            }
        })
        .detach();
        let new_category = plain("New category name", "", cx);
        cx.subscribe(&new_category, |this, _, _: &InputEvent, cx| {
            this.add_category(cx)
        })
        .detach();
        let login_user = plain("Username", "", cx);
        let login_pass = plain("Password", "", cx);
        login_pass.update(cx, |i, _| i.secret = true);
        for input in [&login_user, &login_pass] {
            cx.subscribe(input, |this, _, _: &InputEvent, cx| {
                this.password_sign_in(cx)
            })
            .detach();
        }
        let search = cx.new(|cx| TextInput::new("Search settings…", cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let font_search = plain("Search Google Fonts", "", cx);
        cx.observe(&font_search, |this, _, cx| this.filter_fonts(cx))
            .detach();
        let last_preset = {
            let id = crate::theme::active_id(&init_app_theme);
            if id == "custom" { "classic" } else { id }
        };
        let init_dark = crate::theme::is_dark();
        let init_hex_strings: [String; 4] = std::array::from_fn(|slot| {
            crate::theme::format_hex(crate::theme::custom_slot_rgb(
                &init_custom_theme,
                slot,
                init_dark,
            ))
        });
        let custom_wheel_hsv: [(f32, f32, f32); 4] = std::array::from_fn(|slot| {
            crate::theme::rgb_to_hsv(crate::theme::custom_slot_rgb(
                &init_custom_theme,
                slot,
                init_dark,
            ))
        });
        let custom_hex: [Entity<TextInput>; 4] = std::array::from_fn(|slot| {
            let hex = init_hex_strings[slot].clone();
            cx.new(|cx| {
                let mut t = TextInput::new("#RRGGBB", cx);
                t.text = hex;
                t.icon = false;
                t.compact = true;
                t
            })
        });
        for (slot, input) in custom_hex.iter().enumerate() {
            cx.observe(input, move |this, input, cx| {
                let raw = input.read(cx).text.trim().to_string();
                if raw == this.custom_hex_synced[slot] {
                    return;
                }
                this.custom_hex_synced[slot] = raw.clone();
                if let Some(rgb) = crate::theme::parse_hex(&raw) {
                    this.custom_wheel_hsv[slot] = crate::theme::rgb_to_hsv(rgb);
                    let hex = crate::theme::format_hex(rgb);
                    this.store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.custom_theme.set_slot(slot, hex));
                        crate::theme::apply(&s.prefs(), this.last_sys_dark);
                    });
                    cx.refresh_windows();
                }
            })
            .detach();
            cx.subscribe(input, move |this, input, _: &InputEvent, cx| {
                let raw = input.read(cx).text.clone();
                if let Some(rgb) = crate::theme::parse_hex(&raw) {
                    this.sync_custom_slot(slot, rgb, cx);
                }
            })
            .detach();
        }
        let mut s = Settings {
            store,
            host,
            tab: SettingsTab::Appearance,
            search,
            covers_cleared: false,
            pages_cleared: false,
            cookies_cleared: false,
            sync_host,
            sync_key,
            solver,
            solver_status: String::new(),
            solver_testing: false,
            torrserver_port,
            torrserver_status: String::new(),
            torrserver_busy: false,
            torrserver_running: false,
            torrserver_managed: false,
            torrserver_installed: false,
            user_agent,
            doh_url,
            doh_bootstrap,
            export_dir,
            network_note: String::new(),
            maintenance_note: String::new(),
            logs_open: false,
            renaming: None,
            log_note: String::new(),
            new_category,
            signing_in: None,
            track_note: String::new(),
            login_open: None,
            login_user,
            login_pass,
            backup_note: String::new(),
            font_open: None,
            font_files: vec![],
            font_matches: vec![],
            font_search,
            downloading: vec![],
            font_failed: None,
            slider_drag: Rc::new(Cell::new(None)),
            last_preset,
            custom_hex,
            custom_hex_synced: init_hex_strings,
            custom_wheel_open: None,
            custom_wheel_hsv,
            wheel_drag: Rc::new(Cell::new(None)),
            last_sys_dark: init_dark,
            bg_units_written: crate::background::unit_files_exist(),
            bg_timer_enabled: crate::background::is_timer_enabled_native(),
            bg_service_note: String::new(),
            scroll: gpui::ScrollHandle::new(),
            font_scroll: Default::default(),
        };
        s.refresh_torrserver_status(cx);
        s
    }

    fn sync_custom_slot(&mut self, slot: usize, rgb: u32, cx: &mut Context<Self>) {
        let hex = crate::theme::format_hex(rgb);
        self.custom_hex_synced[slot] = hex.clone();
        self.custom_wheel_hsv[slot] = crate::theme::rgb_to_hsv(rgb);
        self.custom_hex[slot].update(cx, |i, cx| {
            i.clear(cx);
            i.text = hex;
            cx.notify();
        });
    }

    fn sync_all_custom_slots(&mut self, dark: bool, preset_only: bool, cx: &mut Context<Self>) {
        let custom = self.store.read(cx).prefs().custom_theme.clone();
        for slot in 0..4 {
            if preset_only && crate::theme::parse_hex(custom.slot(slot)).is_some() {
                continue;
            }
            let rgb = crate::theme::custom_slot_rgb(&custom, slot, dark);
            self.sync_custom_slot(slot, rgb, cx);
        }
    }

    fn apply_custom_hsv(
        &mut self,
        slot: usize,
        h: f32,
        s: f32,
        v: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hsv = (h.rem_euclid(360.0), s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
        self.custom_wheel_hsv[slot] = hsv;
        let rgb = crate::theme::hsv_to_rgb(hsv.0, hsv.1, hsv.2);
        let hex = crate::theme::format_hex(rgb);
        self.custom_hex_synced[slot] = hex.clone();
        self.custom_hex[slot].update(cx, |i, cx| {
            i.clear(cx);
            i.text = hex.clone();
            cx.notify();
        });
        self.store.update(cx, |s, cx| {
            s.edit_prefs(cx, |p| p.custom_theme.set_slot(slot, hex));
            crate::theme::apply(&s.prefs(), crate::theme::system_dark(window));
        });
        window.refresh();
    }

    fn add_category(&mut self, cx: &mut Context<Self>) {
        let name = self.new_category.read(cx).text.clone();
        self.store.update(cx, |s, cx| s.add_category(&name, cx));
        self.new_category.update(cx, |i, cx| i.clear(cx));
        crate::sync::run(self.store.clone(), cx);
    }

    fn start_rename(
        &mut self,
        order: i64,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self
            .renaming
            .take()
            .map_or_else(|| window.focused(cx), |r| r.before);
        let input = cx.new(|cx| {
            let mut t = TextInput::new("Category name", cx);
            t.text = name.to_string();
            t.icon = false;
            t
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        let _subs = [
            cx.subscribe_in(&input, window, |this, _, _: &InputEvent, window, cx| {
                this.save_rename(window, cx)
            }),
            cx.observe(&input, |_, _, cx| cx.notify()),
        ];
        self.renaming = Some(Renaming {
            order,
            input,
            before,
            _subs,
        });
        cx.notify();
    }

    fn save_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = &self.renaming else { return };
        let (order, name) = (r.order, r.input.read(cx).text.clone());
        if name.trim().is_empty() || self.store.read(cx).category_name_taken(order, &name) {
            return;
        }
        self.store
            .update(cx, |s, cx| s.rename_category(order, &name, cx));
        self.stop_rename(window, cx);
        crate::sync::run(self.store.clone(), cx);
    }

    fn stop_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(before) = self.renaming.take().and_then(|r| r.before) {
            before.focus(window, cx);
        }
        cx.notify();
    }

    fn rename_row(
        &self,
        order: i64,
        input: Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let name = input.read(cx).text.clone();
        let taken = self.store.read(cx).category_name_taken(order, &name);
        let ready = !taken && !name.trim().is_empty();
        let save = small_button("rename-save", "Save", true);
        div()
            .w_full()
            .py(u(6.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .capture_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape"
                    && this
                        .renaming
                        .as_ref()
                        .is_some_and(|r| !r.input.read(cx).is_composing())
                {
                    cx.stop_propagation();
                    this.stop_rename(window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(12.))
                    .child(div().flex_1().min_w_0().child(input))
                    .child(if ready {
                        save.on_click(
                            cx.listener(|this, _, window, cx| this.save_rename(window, cx)),
                        )
                    } else {
                        save.opacity(0.45).cursor_default()
                    })
                    .child(
                        small_button("rename-cancel", "Cancel", false).on_click(
                            cx.listener(|this, _, window, cx| this.stop_rename(window, cx)),
                        ),
                    ),
            )
            .children(taken.then(|| {
                div()
                    .pt(u(6.))
                    .text_size(u(12.))
                    .text_color(rgb(crate::theme().warning))
                    .child(format!(
                        "You already have a category called {}",
                        name.trim()
                    ))
            }))
    }
    /// Sends what's typed in the sign-in form to Kitsu or MangaUpdates.
    fn password_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(tracker) = self.login_open.filter(|_| self.signing_in.is_none()) else {
            return;
        };
        let (user, pass) = (
            self.login_user.read(cx).text.trim().to_string(),
            self.login_pass.read(cx).text.clone(),
        );
        if user.is_empty() || pass.is_empty() {
            return;
        }
        self.signing_in = Some(tracker);
        self.track_note = format!("Signing in to {}…", crate::track::name(tracker));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::track::password_login(tracker, &user, &pass) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.signing_in = None;
                this.track_note = match result {
                    Ok(login) => {
                        this.store
                            .update(cx, |s, cx| s.set_login(tracker, Some(login), cx));
                        this.login_open = None;
                        for input in [&this.login_user, &this.login_pass] {
                            input.update(cx, |i, cx| i.clear(cx));
                        }
                        String::new()
                    }
                    Err(e) => e,
                };
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the site's sign-in page and waits on its own thread for the browser to come back.
    fn sign_in(&mut self, tracker: i64, cx: &mut Context<Self>) {
        let (url, state, verifier) = match crate::track::login_url(tracker) {
            Ok(x) => x,
            Err(e) => {
                self.track_note = e;
                return cx.notify();
            }
        };
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::track::finish_login(tracker, &state, &verifier));
        });
        cx.open_url(&url);
        self.signing_in = Some(tracker);
        self.track_note = format!(
            "Finish signing in to {} in your browser…",
            crate::track::name(tracker)
        );
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = rx
                .await
                .unwrap_or_else(|_| Err("Signing in stopped.".into()));
            let _ = this.update(cx, |this, cx| {
                this.signing_in = None;
                this.track_note = match result {
                    Ok(login) => {
                        this.store
                            .update(cx, |s, cx| s.set_login(tracker, Some(login), cx));
                        String::new()
                    }
                    Err(e) => e,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn export_backup(&mut self, cx: &mut Context<Self>) {
        let (bytes, count) = match self.store.read(cx).backup() {
            Ok(x) => x,
            Err(e) => {
                self.backup_note = e;
                return cx.notify();
            }
        };
        let home = std::env::home_dir().unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some("nano.tachibk"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let note = match std::fs::write(&path, bytes) {
                Ok(()) => format!("Saved {count} series to {}", path.display()),
                Err(e) => format!("Couldn't save the backup: {e}"),
            };
            let _ = this.update(cx, |this, cx| {
                this.backup_note = note;
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_downloads(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                set_downloads(&this.store, cx, |p| {
                    p.download_dir = crate::portable::stored(&path)
                })
            });
        })
        .detach();
    }

    fn pick_export_dir(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let stored = crate::portable::stored(&path);
            let _ = this.update(cx, |this, cx| {
                this.export_dir.update(cx, |i, cx| {
                    i.clear(cx);
                    i.text = stored.clone();
                    cx.notify();
                });
                this.store
                    .update(cx, |s, cx| s.edit_prefs(cx, |p| p.export_dir = stored));
            });
        })
        .detach();
    }

    fn import_backup(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let restored = std::fs::read(&path)
                    .map_err(|e| format!("Couldn't open the file: {e}"))
                    .and_then(|b| this.store.update(cx, |s, cx| s.restore(b, cx)));
                this.backup_note = match restored {
                    Ok(n) => {
                        crate::sync::run(this.store.clone(), cx);
                        format!("Restored {n} series")
                    }
                    Err(e) => e,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn scan_fonts(&mut self, cx: &mut Context<Self>) {
        fonts::load(cx);
        self.font_files = fonts::files();
        self.filter_fonts(cx);
    }

    fn filter_fonts(&mut self, cx: &mut Context<Self>) {
        let query = self.font_search.read(cx).text.trim().to_lowercase();
        self.font_matches = fonts::google()
            .iter()
            .copied()
            .filter(|n| n.to_lowercase().contains(&query))
            .collect();
        cx.notify();
    }

    fn download_font(&mut self, name: &'static str, cx: &mut Context<Self>) {
        if self.downloading.contains(&name) {
            return;
        }
        self.downloading.push(name);
        self.font_failed = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { fonts::download(name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.downloading.retain(|n| *n != name);
                match result {
                    Ok(_) => this.scan_fonts(cx),
                    Err(e) => this.font_failed = Some((name, e)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_font(&mut self, slot: usize, family: Option<&'static str>, cx: &mut Context<Self>) {
        let key = fonts::SLOTS[slot].0.to_string();
        self.font_open = None;
        self.store.update(cx, |s, cx| {
            s.edit_prefs(cx, |p| match family {
                Some(f) => drop(p.fonts.insert(key, f.to_string())),
                None => drop(p.fonts.remove(&key)),
            })
        });
        fonts::choose(&self.store.read(cx).prefs().fonts);
        cx.refresh_windows();
    }

    fn sync_now(&mut self, cx: &mut Context<Self>) {
        let (host, key) = (
            self.sync_host.read(cx).text.clone(),
            self.sync_key.read(cx).text.clone(),
        );
        self.store
            .update(cx, |s, cx| s.set_sync_account(&host, &key, cx));
        crate::sync::run_manual(self.store.clone(), cx);
    }

    fn apply_network_config(&mut self, cx: &mut Context<Self>) {
        let ua = self.user_agent.read(cx).text.trim().to_string();
        let doh_url = self.doh_url.read(cx).text.trim().to_string();
        let doh_bootstrap = self.doh_bootstrap.read(cx).text.trim().to_string();
        self.store.update(cx, |s, cx| {
            s.edit_prefs(cx, |p| {
                p.custom_user_agent = ua;
                p.doh_custom_url = doh_url;
                p.doh_bootstrap = doh_bootstrap;
            });
        });
        let prefs = self.store.read(cx).prefs().clone();
        crate::apply_host_network_config(self.host.clone(), prefs, cx);
        self.network_note = "Applied to extension host".into();
        cx.notify();
    }

    fn reset_user_agent(&mut self, cx: &mut Context<Self>) {
        self.user_agent.update(cx, |i, cx| {
            i.text.clear();
            cx.notify();
        });
        self.store.update(cx, |s, cx| {
            s.edit_prefs(cx, |p| p.custom_user_agent.clear())
        });
        let prefs = self.store.read(cx).prefs().clone();
        crate::apply_host_network_config(self.host.clone(), prefs, cx);
        self.network_note = "Reset to default User-Agent".into();
        cx.notify();
    }

    fn set_doh_provider(&mut self, provider: DohProvider, cx: &mut Context<Self>) {
        let doh_url = self.doh_url.read(cx).text.trim().to_string();
        let doh_bootstrap = self.doh_bootstrap.read(cx).text.trim().to_string();
        self.store.update(cx, |s, cx| {
            s.edit_prefs(cx, |p| {
                p.doh_provider = provider;
                p.doh_custom_url = doh_url;
                p.doh_bootstrap = doh_bootstrap;
            });
        });
        let prefs = self.store.read(cx).prefs().clone();
        crate::apply_host_network_config(self.host.clone(), prefs, cx);
        self.network_note = if provider == DohProvider::Off {
            "DNS-over-HTTPS disabled".into()
        } else {
            "DNS-over-HTTPS updated".into()
        };
        cx.notify();
    }

    fn test_solver(&mut self, cx: &mut Context<Self>) {
        if self.solver_testing {
            return;
        }
        let url = self.solver.read(cx).text.trim().to_string();
        self.solver_testing = true;
        self.solver_status = "Testing…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::solver::test_connection(&url) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.solver_testing = false;
                this.solver_status = match result {
                    Ok(msg) | Err(msg) => msg,
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_torrserver_status(&mut self, st: crate::torrserver::Status, note: Option<String>) {
        self.torrserver_running = st.running;
        self.torrserver_managed = st.managed;
        self.torrserver_installed = st.installed;
        self.torrserver_status = if let Some(msg) = note {
            msg
        } else if st.downloading {
            "Downloading TorrServer…".into()
        } else if st.running {
            crate::torrserver::format_running(st.port, st.version.as_deref().unwrap_or_default())
        } else if let Some(err) = st.last_error {
            err
        } else if st.installed {
            "Stopped".into()
        } else {
            "Not downloaded".into()
        };
    }

    fn refresh_torrserver_status(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let st = cx
                .background_executor()
                .spawn(async move { crate::torrserver::inspect_status() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply_torrserver_status(st, None);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_torrserver_process(&mut self, cx: &mut Context<Self>) {
        if self.torrserver_busy {
            return;
        }
        let stopping = self.torrserver_running && self.torrserver_managed;
        self.torrserver_busy = true;
        self.torrserver_status = if stopping {
            "Stopping…".into()
        } else {
            "Starting…".into()
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (msg, st) = cx
                .background_executor()
                .spawn(async move {
                    let msg = if stopping {
                        crate::torrserver::stop();
                        Some("Stopped".into())
                    } else {
                        match crate::torrserver::start_manual() {
                            Ok(ok) => Some(ok),
                            Err(err) => Some(err),
                        }
                    };
                    (msg, crate::torrserver::inspect_status())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.torrserver_busy = false;
                this.apply_torrserver_status(st, msg);
                cx.notify();
            });
        })
        .detach();
    }

    fn download_torrserver(&mut self, cx: &mut Context<Self>) {
        if self.torrserver_busy {
            return;
        }
        self.torrserver_busy = true;
        self.torrserver_status = "Downloading TorrServer…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (msg, st) = cx
                .background_executor()
                .spawn(async move {
                    let msg = match crate::torrserver::download_latest() {
                        Ok(ok) => Some(ok),
                        Err(err) => Some(err),
                    };
                    (msg, crate::torrserver::inspect_status())
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.torrserver_busy = false;
                this.apply_torrserver_status(st, msg);
                cx.notify();
            });
        })
        .detach();
    }

    fn clear_all_cookies(&mut self, cx: &mut Context<Self>) {
        crate::webviews::clear_cookies(cx);
        let host = self.host.clone();
        cx.spawn(async move |_, _| {
            let _ = host.clear_all_cookies().await;
        })
        .detach();
        self.cookies_cleared = true;
        self.network_note = "Cleared host cookies and webview data".into();
        cx.notify();
    }

    fn export_logs(&mut self, cx: &mut Context<Self>) {
        let dump = crate::logs::format_dump();
        let home = std::env::home_dir().unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home, Some("nano-tail-logs.txt"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let note = match std::fs::write(&path, dump) {
                Ok(()) => format!("Saved log dump to {}", path.display()),
                Err(e) => format!("Couldn't save logs: {e}"),
            };
            let _ = this.update(cx, |this, cx| {
                this.log_note = note;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let clear = small_button(
            "covers-clear",
            if self.covers_cleared {
                "Cleared"
            } else {
                "Clear"
            },
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            crate::covers::clear_cache();
            this.covers_cleared = true;
            cx.notify();
        }));
        let storage = div()
            .w_full()
            .py(u(14.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Cover cache"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                        "Covers are kept for a week, so sites aren’t asked (or verified) again. Clear to fetch every cover fresh.",
                    )),
            )
            .child(clear);
        let cap = self.store.read(cx).page_cache_mb();
        let caps = crate::page_cache::CAPS_MB.map(|mb| {
            let label = if mb >= 1024 {
                format!("{} GB", mb / 1024)
            } else {
                format!("{mb} MB")
            };
            let store = self.store.clone();
            small_button(("page-cap", mb as usize), "", mb == cap)
                .child(label)
                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_page_cache_mb(mb, cx)))
        });
        let clear_pages = small_button(
            "pages-clear",
            if self.pages_cleared {
                "Cleared"
            } else {
                "Clear"
            },
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            crate::page_cache::clear();
            this.pages_cleared = true;
            cx.notify();
        }));
        let pages = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Page cache"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Read pages stay on disk, up to the limit."),
                    ),
            )
            .child(div().flex_none().flex().gap(u(6.)).children(caps))
            .child(clear_pages);
        let categories = self.store.read(cx).categories();
        let tab_order = self.store.read(cx).category_display_order();
        let tab_len = tab_order.len();
        let category_rows = (0..tab_len)
            .filter_map(|i| {
                let tab_id = tab_order[i];
                let (name, builtin) = if tab_id == crate::store::ALL_CATEGORY {
                    ("All".to_string(), true)
                } else if tab_id == crate::store::DEFAULT_CATEGORY {
                    ("Default".to_string(), true)
                } else {
                    let found = categories.iter().find(|c| c.order == tab_id)?;
                    (found.name.to_string(), false)
                };
                let id_key = match tab_id {
                    crate::store::ALL_CATEGORY => usize::MAX - 1,
                    crate::store::DEFAULT_CATEGORY => usize::MAX,
                    o => o as usize,
                };
                if !builtin
                    && let Some(input) = self
                        .renaming
                        .as_ref()
                        .filter(|r| r.order == tab_id)
                        .map(|r| r.input.clone())
                {
                    return Some(self.rename_row(tab_id, input, cx).into_any_element());
                }
                let prev = (i > 0).then(|| tab_order[i - 1]);
                let next = (i + 1 < tab_len).then(|| tab_order[i + 1]);
                let rename_name = name.clone();
                Some(
                    div()
                        .py(u(10.))
                        .flex()
                        .items_center()
                        .gap_4()
                        .border_b_1()
                        .border_color(rgb(crate::theme().outline_variant))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .when(builtin, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_size(u(12.))
                                    .text_color(rgb(crate::theme().on_surface_faint))
                                    .child("Built-in"),
                            )
                        })
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(u(6.))
                                .when_some(prev, |d, target| {
                                    d.child(
                                        small_button(("up-category", id_key), "↑", false).on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                let sync_needed = this.store.update(cx, |s, cx| {
                                                    s.reorder_category_tab(tab_id, target, cx).1
                                                });
                                                if sync_needed {
                                                    crate::sync::run(this.store.clone(), cx);
                                                }
                                            }),
                                        ),
                                    )
                                })
                                .when_some(next, |d, target| {
                                    d.child(
                                        small_button(("down-category", id_key), "↓", false)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let sync_needed = this.store.update(cx, |s, cx| {
                                                    s.reorder_category_tab(tab_id, target, cx).1
                                                });
                                                if sync_needed {
                                                    crate::sync::run(this.store.clone(), cx);
                                                }
                                            })),
                                    )
                                })
                                .when(!builtin, |d| {
                                    d.child(
                                        small_button(("rename-category", id_key), "Rename", false)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.start_rename(tab_id, &rename_name, window, cx);
                                            })),
                                    )
                                    .child(
                                        small_button(("delete-category", id_key), "Delete", false)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.store.update(cx, |s, cx| {
                                                    s.remove_category(tab_id, cx)
                                                });
                                                crate::sync::run(this.store.clone(), cx);
                                            })),
                                    )
                                }),
                        )
                        .into_any_element(),
                )
            })
            .collect::<Vec<_>>();
        let category_dial = self.store.read(cx).prefs().category_dial;
        let category_picker =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, category_dial == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.category_dial = value))
                })
            };
        let categorized_display = self.store.read(cx).prefs().categorized_display;
        let categorized_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, categorized_display == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.categorized_display = value)
                    })
                })
            };
        let picker_row = div()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Category picker"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child(
                                "A tab strip across the library, or the dial beside the filters.",
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(category_picker(
                        "category-tabs",
                        "Tabs",
                        false,
                        self.store.clone(),
                    ))
                    .child(category_picker(
                        "category-dial",
                        "Dial",
                        true,
                        self.store.clone(),
                    )),
            );
        let categorized_row = div()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Categorized display"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Keep a separate sort for each category tab."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(categorized_chip(
                        "categorized-off",
                        "Off",
                        false,
                        self.store.clone(),
                    ))
                    .child(categorized_chip(
                        "categorized-on",
                        "On",
                        true,
                        self.store.clone(),
                    )),
            );
        let categories = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(crate::theme().outline_variant))
            .children(category_rows)
            .child(picker_row)
            .child(categorized_row)
            .child(
                div()
                    .py(u(12.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().flex_1().max_w(u(420.)).child(self.new_category.clone()))
                    .child(small_button("add-category", "Add", true).on_click(cx.listener(|this, _, _, cx| this.add_category(cx)))),
            )
            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                "Shelves for your library, shown above it. Put a series in one from its page. They sync with your phone through SyncYomi.",
            ));
        let auto = self.store.read(cx).prefs().auto_download;
        let auto_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, auto == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.auto_download = value))
                })
            };
        let folder = crate::downloads::dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default();
        let downloads = div()
            .w_full()
            .py(u(14.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Download new chapters"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child(format!("Downloads new library chapters to {folder}")),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(auto_chip("auto-off", "Off", false, self.store.clone()))
                    .child(auto_chip("auto-on", "On", true, self.store.clone())),
            );
        let (custom, format) = {
            let p = self.store.read(cx).prefs();
            (!p.download_dir.is_empty(), p.download_format)
        };
        let format_chip = |id: &'static str,
                           label: &'static str,
                           value: crate::downloads::Format,
                           store: Entity<Store>| {
            small_button(id, label, format == value)
                .on_click(move |_, _, cx| set_downloads(&store, cx, |p| p.download_format = value))
        };
        let row = |title: &'static str, note: String, controls: gpui::Div| {
            div()
                .w_full()
                .py(u(14.))
                .border_b_1()
                .border_color(rgb(crate::theme().outline_variant))
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .min_w(u(120.))
                        .flex()
                        .flex_col()
                        .gap(u(4.))
                        .child(
                            div()
                                .text_size(u(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(u(13.))
                                .text_color(rgb(crate::theme().on_surface_variant))
                                .child(note),
                        ),
                )
                .child(controls.flex_none().flex().gap(u(6.)))
        };
        let location = row(
            "Downloads folder",
            format!("{folder}. Chapters already downloaded stay where they are."),
            div()
                .child(
                    small_button("folder-change", "Change", false)
                        .on_click(cx.listener(|this, _, _, cx| this.pick_downloads(cx))),
                )
                .children(custom.then(|| {
                    small_button("folder-reset", "Default", false).on_click({
                        let store = self.store.clone();
                        move |_, _, cx| set_downloads(&store, cx, |p| p.download_dir.clear())
                    })
                })),
        );
        let kind = row(
            "Download format",
            "Pages is a folder of images, as Mihon keeps them. CBZ is one archive per chapter. Applies to new downloads, and both read the same.".into(),
            div().child(format_chip("format-pages", "Pages", crate::downloads::Format::Pages, self.store.clone())).child(format_chip("format-cbz", "CBZ", crate::downloads::Format::Cbz, self.store.clone())),
        );
        let (at_once, pages_at_once) = {
            let p = self.store.read(cx).prefs();
            (
                p.download_sources
                    .unwrap_or(crate::downloads::DEFAULT_SOURCES),
                p.download_pages.unwrap_or(crate::downloads::DEFAULT_PAGES),
            )
        };
        let unlimited = at_once == 0;
        let set_sources = {
            let store = self.store.clone();
            move |n: u32, cx: &mut gpui::App| {
                set_downloads(&store, cx, |p| p.download_sources = Some(n))
            }
        };
        let set_pages = {
            let store = self.store.clone();
            move |n: u32, cx: &mut gpui::App| {
                set_downloads(&store, cx, |p| p.download_pages = Some(n))
            }
        };
        let shown = if unlimited {
            crate::downloads::DEFAULT_SOURCES
        } else {
            at_once
        };
        let toggle = {
            let set = set_sources.clone();
            move |cx: &mut gpui::App| set(if unlimited { shown } else { 0 }, cx)
        };
        let sources_limit = row(
            "Sources at once",
            "How many sources download side by side.".into(),
            div()
                .child(
                    small_button("sources-unlimited", "No limit", unlimited)
                        .on_click(move |_, _, cx| toggle(cx)),
                )
                .child(stepper("sources", shown, 10, unlimited, set_sources)),
        );
        let pages_limit = row(
            "Pages at once",
            "How many pages each source downloads together.".into(),
            div().child(stepper("pages", pages_at_once, 15, false, set_pages)),
        );
        let hash = self.store.read(cx).prefs().download_filename_hash;
        let hash_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, hash == value).on_click(move |_, _, cx| {
                    set_downloads(&store, cx, |p| p.download_filename_hash = value)
                })
            };
        let hash_row = row(
            "Chapter filename hash",
            "Appends a short hash to new chapter folders and CBZ files to avoid name collisions."
                .into(),
            div()
                .child(hash_chip("hash-off", "Off", false, self.store.clone()))
                .child(hash_chip("hash-on", "On", true, self.store.clone())),
        );
        let slots = self.store.read(cx).prefs().download_slots;
        let slot_chip =
            |id: &'static str, label: &'static str, value: u32, store: Entity<Store>| {
                small_button(id, label, slots == value).on_click(move |_, _, cx| {
                    set_downloads(&store, cx, |p| p.download_slots = value)
                })
            };
        let slots_row = row(
            "Download slots",
            "Chapters downloading at once.".into(),
            div()
                .child(slot_chip("slots-1", "1", 1, self.store.clone()))
                .child(slot_chip("slots-2", "2", 2, self.store.clone()))
                .child(slot_chip("slots-3", "3", 3, self.store.clone()))
                .child(slot_chip("slots-4", "4", 4, self.store.clone()))
                .child(slot_chip("slots-5", "5", 5, self.store.clone())),
        );
        let speed = self.store.read(cx).prefs().download_speed_limit;
        let speed_chip =
            |id: &'static str, label: &'static str, value: i64, store: Entity<Store>| {
                small_button(id, label, speed == value).on_click(move |_, _, cx| {
                    set_downloads(&store, cx, |p| p.download_speed_limit = value)
                })
            };
        let speed_row = row(
            "Speed limit",
            "Paces page downloads; Off is unlimited.".into(),
            div()
                .child(speed_chip("speed-0", "Off", 0, self.store.clone()))
                .child(speed_chip(
                    "speed-256",
                    "256 KiB/s",
                    256,
                    self.store.clone(),
                ))
                .child(speed_chip(
                    "speed-512",
                    "512 KiB/s",
                    512,
                    self.store.clone(),
                ))
                .child(speed_chip(
                    "speed-1024",
                    "1 MiB/s",
                    1024,
                    self.store.clone(),
                ))
                .child(speed_chip(
                    "speed-2048",
                    "2 MiB/s",
                    2048,
                    self.store.clone(),
                )),
        );
        let ahead = self.store.read(cx).prefs().download_ahead;
        let ahead_chip =
            |id: &'static str, label: &'static str, value: u32, store: Entity<Store>| {
                small_button(id, label, ahead == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.download_ahead = value))
                })
            };
        let ahead_row = row(
            "Download ahead",
            "While reading a downloaded chapter, queue this many upcoming unread chapters.".into(),
            div()
                .child(ahead_chip("ahead-0", "Off", 0, self.store.clone()))
                .child(ahead_chip("ahead-1", "1", 1, self.store.clone()))
                .child(ahead_chip("ahead-2", "2", 2, self.store.clone()))
                .child(ahead_chip("ahead-3", "3", 3, self.store.clone()))
                .child(ahead_chip("ahead-5", "5", 5, self.store.clone()))
                .child(ahead_chip("ahead-10", "10", 10, self.store.clone())),
        );
        let remove_after = self.store.read(cx).prefs().remove_after_read;
        let remove_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, remove_after == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.remove_after_read = value)
                    })
                })
            };
        let remove_read_row = row(
            "Remove after read",
            "Deletes a chapter's download when it's marked read, unless it's bookmarked or in an excluded category.".into(),
            div().child(remove_chip("remove-off", "Off", false, self.store.clone())).child(remove_chip("remove-on", "On", true, self.store.clone())),
        );
        let remove_bookmarked = self.store.read(cx).prefs().remove_bookmarked;
        let bookmark_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, remove_bookmarked == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.remove_bookmarked = value)
                    })
                })
            };
        let remove_bookmarked_row = row(
            "Also remove bookmarked",
            "When remove after read is on, bookmarked chapters stay unless this is on.".into(),
            div()
                .child(bookmark_chip(
                    "remove-bookmarked-keep",
                    "Keep",
                    false,
                    self.store.clone(),
                ))
                .child(bookmark_chip(
                    "remove-bookmarked-remove",
                    "Remove",
                    true,
                    self.store.clone(),
                )),
        );
        let remove_offset = self.store.read(cx).prefs().remove_after_read_offset;
        let offset_chip =
            |id: &'static str, label: &'static str, value: i64, store: Entity<Store>| {
                small_button(id, label, remove_offset == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.remove_after_read_offset = value)
                    })
                })
            };
        let remove_offset_row = row(
            "Remove N before it",
            "When remove after read is on, also delete this many chapters before the read one."
                .into(),
            div()
                .child(offset_chip("offset-0", "0", 0, self.store.clone()))
                .child(offset_chip("offset-1", "1", 1, self.store.clone()))
                .child(offset_chip("offset-2", "2", 2, self.store.clone()))
                .child(offset_chip("offset-3", "3", 3, self.store.clone()))
                .child(offset_chip("offset-4", "4", 4, self.store.clone())),
        );
        let excluded = self
            .store
            .read(cx)
            .prefs()
            .remove_exclude_categories
            .clone();
        let cats = self.store.read(cx).categories();
        let all_cats: Vec<(i64, String)> =
            std::iter::once((crate::store::DEFAULT_CATEGORY, "Default".to_string()))
                .chain(cats.iter().map(|c| (c.order, c.name.clone())))
                .collect();
        let cat_id = |prefix: &'static str, order: i64| {
            (
                prefix,
                if order == crate::store::DEFAULT_CATEGORY {
                    usize::MAX
                } else {
                    order as usize
                },
            )
        };
        let exclude_rows: Vec<_> = all_cats
            .iter()
            .map(|(order, name)| {
                let (order, on, store) = (*order, excluded.contains(order), self.store.clone());
                small_button(cat_id("remove-exclude", order), name.clone(), on).on_click(
                    move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                match p.remove_exclude_categories.iter().position(|o| *o == order) {
                                    Some(i) => _ = p.remove_exclude_categories.remove(i),
                                    None => p.remove_exclude_categories.push(order),
                                }
                            })
                        })
                    },
                )
            })
            .collect();
        let exclude_cats = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Excluded categories"))
            .child(div().pt(u(2.)).pb(u(10.)).text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Downloads in a chosen category are kept even when remove after read is on."))
            .child(div().flex().flex_wrap().gap(u(8.)).children(exclude_rows));
        let unread_only = self.store.read(cx).prefs().auto_download_unread_only;
        let unread_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, unread_only == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.auto_download_unread_only = value)
                    })
                })
            };
        let unread_row = row(
            "Unread only",
            "When download new chapters is on, skip chapters already marked read.".into(),
            div()
                .child(unread_chip("unread-off", "Off", false, self.store.clone()))
                .child(unread_chip("unread-on", "On", true, self.store.clone())),
        );
        let included = self.store.read(cx).prefs().auto_download_include.clone();
        let include_rows: Vec<_> = all_cats
            .iter()
            .map(|(order, name)| {
                let (order, on, store) = (*order, included.contains(order), self.store.clone());
                small_button(cat_id("auto-include", order), name.clone(), on).on_click(
                    move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                match p.auto_download_include.iter().position(|o| *o == order) {
                                    Some(i) => _ = p.auto_download_include.remove(i),
                                    None => p.auto_download_include.push(order),
                                }
                            })
                        })
                    },
                )
            })
            .collect();
        let include_cats = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(u(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Download in categories"),
            )
            .child(
                div()
                    .pt(u(2.))
                    .pb(u(10.))
                    .text_size(u(13.))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child("Leave empty to download new chapters in every category."),
            )
            .child(div().flex().flex_wrap().gap(u(8.)).children(include_rows));
        let skipped = self.store.read(cx).prefs().auto_download_exclude.clone();
        let exclude_rows: Vec<_> = all_cats
            .iter()
            .map(|(order, name)| {
                let (order, on, store) = (*order, skipped.contains(order), self.store.clone());
                small_button(cat_id("auto-exclude", order), name.clone(), on).on_click(
                    move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                match p.auto_download_exclude.iter().position(|o| *o == order) {
                                    Some(i) => _ = p.auto_download_exclude.remove(i),
                                    None => p.auto_download_exclude.push(order),
                                }
                            })
                        })
                    },
                )
            })
            .collect();
        let skip_cats = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(u(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Skip categories"),
            )
            .child(
                div()
                    .pt(u(2.))
                    .pb(u(10.))
                    .text_size(u(13.))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child("New chapters in a chosen category are never auto-downloaded."),
            )
            .child(div().flex().flex_wrap().gap(u(8.)).children(exclude_rows));
        let display_mode = self.store.read(cx).prefs().library_display_mode;
        let display_chip = |id: &'static str,
                            label: &'static str,
                            value: crate::store::LibraryDisplayMode,
                            store: Entity<Store>| {
            small_button(id, label, display_mode == value).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.library_display_mode = value)
                })
            })
        };
        let library_display_row = div()
            .w_full()
            .py(u(14.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Display mode"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Choose how series appear in the Library."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .gap(u(6.))
                    .child(display_chip(
                        "lib-mode-comfortable",
                        "Comfortable",
                        crate::store::LibraryDisplayMode::ComfortableGrid,
                        self.store.clone(),
                    ))
                    .child(display_chip(
                        "lib-mode-compact",
                        "Compact",
                        crate::store::LibraryDisplayMode::CompactGrid,
                        self.store.clone(),
                    ))
                    .child(display_chip(
                        "lib-mode-cover",
                        "Cover only",
                        crate::store::LibraryDisplayMode::CoverOnlyGrid,
                        self.store.clone(),
                    ))
                    .child(display_chip(
                        "lib-mode-list",
                        "List",
                        crate::store::LibraryDisplayMode::List,
                        self.store.clone(),
                    )),
            );
        let badges = self.store.read(cx).prefs().library_badges;
        let badge_chip = |id: &'static str,
                          label: &'static str,
                          on: bool,
                          flip: fn(&mut crate::store::LibraryBadges),
                          store: Entity<Store>| {
            small_button(id, label, on).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| flip(&mut p.library_badges))
                })
            })
        };
        let library_badges_row = row(
            "Cover badges",
            "Choose which badges appear on library series covers and rows.".into(),
            div()
                .flex_wrap()
                .child(badge_chip(
                    "lib-badge-unread",
                    "Unread",
                    badges.unread,
                    |b| b.unread = !b.unread,
                    self.store.clone(),
                ))
                .child(badge_chip(
                    "lib-badge-downloaded",
                    "Downloaded",
                    badges.downloaded,
                    |b| b.downloaded = !b.downloaded,
                    self.store.clone(),
                ))
                .child(badge_chip(
                    "lib-badge-local",
                    "Local",
                    badges.local,
                    |b| b.local = !b.local,
                    self.store.clone(),
                ))
                .child(badge_chip(
                    "lib-badge-language",
                    "Language",
                    badges.language,
                    |b| b.language = !b.language,
                    self.store.clone(),
                )),
        );
        let (source_buttons_on, source_buttons_pinned_only) = {
            let p = self.store.read(cx).prefs();
            (
                p.library_source_buttons,
                p.library_source_buttons_pinned_only,
            )
        };
        let source_buttons_chip = |id: &'static str,
                                   label: &'static str,
                                   on: bool,
                                   pinned_only: bool,
                                   store: Entity<Store>| {
            let active = if !on {
                !source_buttons_on
            } else {
                source_buttons_on && source_buttons_pinned_only == pinned_only
            };
            small_button(id, label, active).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| {
                        p.library_source_buttons = on;
                        if on {
                            p.library_source_buttons_pinned_only = pinned_only;
                        }
                    })
                })
            })
        };
        let library_source_buttons_row = row(
            "Source buttons in Library",
            "Show quick source buttons above Continue Reading beside the series and unread count."
                .into(),
            div()
                .child(source_buttons_chip(
                    "lib-source-btns-off",
                    "Off",
                    false,
                    false,
                    self.store.clone(),
                ))
                .child(source_buttons_chip(
                    "lib-source-btns-all",
                    "All",
                    true,
                    false,
                    self.store.clone(),
                ))
                .child(source_buttons_chip(
                    "lib-source-btns-pinned",
                    "Pinned",
                    true,
                    true,
                    self.store.clone(),
                )),
        );
        let skip_hidden = self.store.read(cx).prefs().skip_hidden_scanlators;
        let hidden_chip =
            |id: &'static str, label: &'static str, skip: bool, store: Entity<Store>| {
                small_button(id, label, skip_hidden == skip).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.skip_hidden_scanlators = skip)
                    })
                })
            };
        let count_hidden_row = row(
            "Count hidden scanlators",
            "Include scanlators you've hidden when counting new and read chapters.".into(),
            div()
                .child(hidden_chip(
                    "count-hidden-off",
                    "Off",
                    true,
                    self.store.clone(),
                ))
                .child(hidden_chip(
                    "count-hidden-on",
                    "On",
                    false,
                    self.store.clone(),
                )),
        );
        let hide_komga_name = self.store.read(cx).prefs().hide_komga_source_name;
        let hide_komga_chip =
            |id: &'static str, label: &'static str, hide: bool, store: Entity<Store>| {
                small_button(id, label, hide_komga_name == hide).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.hide_komga_source_name = hide)
                    })
                })
            };
        let hide_komga_row = row(
            "Hide Komga prefix",
            "Show only custom names for Komga sources.".into(),
            div()
                .child(hide_komga_chip(
                    "lib-komga-prefix-off",
                    "Off",
                    false,
                    self.store.clone(),
                ))
                .child(hide_komga_chip(
                    "lib-komga-prefix-on",
                    "On",
                    true,
                    self.store.clone(),
                )),
        );
        let hide_continue_reading = self.store.read(cx).prefs().hide_continue_reading;
        let continue_chip =
            |id: &'static str, label: &'static str, hide: bool, store: Entity<Store>| {
                small_button(id, label, hide_continue_reading == hide).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.hide_continue_reading = hide)
                    })
                })
            };
        let continue_reading_row = row(
            "Continue reading bar",
            "Show recently read series at the top of the Library.".into(),
            div()
                .child(continue_chip(
                    "lib-continue-off",
                    "Off",
                    true,
                    self.store.clone(),
                ))
                .child(continue_chip(
                    "lib-continue-on",
                    "On",
                    false,
                    self.store.clone(),
                )),
        );
        let start_on = {
            let data = self.store.read(cx);
            match data.prefs().start_on.as_str() {
                v if v.parse::<i64>().is_ok_and(|id| {
                    id == crate::store::ALL_CATEGORY || data.hides_category(id)
                }) =>
                {
                    String::new()
                }
                v => v.to_string(),
            }
        };
        let start_choices: Vec<(String, String)> =
            std::iter::once((String::new(), "Library".to_string()))
                .chain(
                    all_cats
                        .iter()
                        .filter(|(order, _)| !self.store.read(cx).hides_category(*order))
                        .map(|(order, name)| (order.to_string(), name.clone())),
                )
                .chain([
                    ("updates".to_string(), "Updates".to_string()),
                    ("history".to_string(), "History".to_string()),
                    ("bookmarks".to_string(), "Bookmarks".to_string()),
                    ("sources".to_string(), "Sources".to_string()),
                ])
                .collect();
        let start_chips: Vec<_> = start_choices
            .into_iter()
            .enumerate()
            .map(|(i, (value, label))| {
                let store = self.store.clone();
                small_button(("start-on", i), label, start_on == value).on_click(move |_, _, cx| {
                    let value = value.clone();
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.start_on = value.clone()))
                })
            })
            .collect();
        let start_on_row = row(
            "Open Nano-Tail on",
            "Screen or category shown when launching the app.".into(),
            div().flex_wrap().children(start_chips),
        );
        let interval = self.store.read(cx).prefs().library_update_interval_hours;
        let interval_chip =
            |id: &'static str, label: &'static str, value: i64, store: Entity<Store>| {
                small_button(id, label, interval == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.library_update_interval_hours = value)
                    })
                })
            };
        let interval_row = row(
            "Check for new chapters",
            "How often the library checks sources for new chapters. Every launch is the default."
                .into(),
            div()
                .child(interval_chip(
                    "int-0",
                    "Every launch",
                    0,
                    self.store.clone(),
                ))
                .child(interval_chip("int-12", "12 h", 12, self.store.clone()))
                .child(interval_chip("int-24", "24 h", 24, self.store.clone()))
                .child(interval_chip("int-48", "48 h", 48, self.store.clone()))
                .child(interval_chip("int-72", "72 h", 72, self.store.clone()))
                .child(interval_chip("int-168", "Weekly", 168, self.store.clone())),
        );
        let (skip_unread, skip_unstarted, skip_completed, hide_updates_badge) = {
            let p = self.store.read(cx).prefs();
            (
                p.update_skip_unread,
                p.update_skip_unstarted,
                p.update_skip_completed,
                p.hide_updates_badge,
            )
        };
        let smart_chip = |id: &'static str,
                          label: &'static str,
                          on: bool,
                          flip: fn(&mut crate::store::Prefs),
                          store: Entity<Store>| {
            small_button(id, label, on)
                .on_click(move |_, _, cx| store.update(cx, |s, cx| s.edit_prefs(cx, flip)))
        };
        let smart_update_row = row(
            "Smart update rules",
            "Skip checking series that match any highlighted rule during library updates.".into(),
            div()
                .flex_wrap()
                .child(smart_chip(
                    "upd-skip-unread",
                    "Skip with unread chapters",
                    skip_unread,
                    |p| p.update_skip_unread = !p.update_skip_unread,
                    self.store.clone(),
                ))
                .child(smart_chip(
                    "upd-skip-unstarted",
                    "Skip unstarted series",
                    skip_unstarted,
                    |p| p.update_skip_unstarted = !p.update_skip_unstarted,
                    self.store.clone(),
                ))
                .child(smart_chip(
                    "upd-skip-completed",
                    "Skip completed series",
                    skip_completed,
                    |p| p.update_skip_completed = !p.update_skip_completed,
                    self.store.clone(),
                )),
        );
        let upd_badge_chip =
            |id: &'static str, label: &'static str, hide: bool, store: Entity<Store>| {
                small_button(id, label, hide_updates_badge == hide).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.hide_updates_badge = hide)
                    })
                })
            };
        let updates_badge_row = row(
            "Updates badge",
            "Show the count of unread new chapters on the Updates sidebar tab.".into(),
            div()
                .child(upd_badge_chip(
                    "upd-badge-off",
                    "Off",
                    true,
                    self.store.clone(),
                ))
                .child(upd_badge_chip(
                    "upd-badge-on",
                    "On",
                    false,
                    self.store.clone(),
                )),
        );
        let update_notifications = self.store.read(cx).prefs().update_notifications;
        let upd_notify_chip =
            |id: &'static str, label: &'static str, on: bool, store: Entity<Store>| {
                small_button(id, label, update_notifications == on).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.update_notifications = on)
                    })
                })
            };
        let updates_notify_row = row(
            "Desktop notifications",
            "Show a system notification when new chapters are found.".into(),
            div()
                .child(upd_notify_chip(
                    "upd-notify-off",
                    "Off",
                    false,
                    self.store.clone(),
                ))
                .child(upd_notify_chip(
                    "upd-notify-on",
                    "On",
                    true,
                    self.store.clone(),
                )),
        );
        let refresh_library_row = row(
            "Refresh library",
            "Check your library categories now for newly released chapters.".into(),
            div().child(
                small_button("upd-refresh-now", "Refresh now", false)
                    .on_click(|_, _, cx| crate::library::refresh(cx)),
            ),
        );
        let upd_include = self.store.read(cx).prefs().library_update_include.clone();
        let upd_include_rows: Vec<_> = all_cats
            .iter()
            .map(|(order, name)| {
                let (order, on, store) = (*order, upd_include.contains(order), self.store.clone());
                small_button(cat_id("upd-include", order), name.clone(), on).on_click(
                    move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                match p.library_update_include.iter().position(|o| *o == order) {
                                    Some(i) => _ = p.library_update_include.remove(i),
                                    None => p.library_update_include.push(order),
                                }
                            })
                        })
                    },
                )
            })
            .collect();
        let upd_include_cats = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(u(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Update in categories"),
            )
            .child(
                div()
                    .pt(u(2.))
                    .pb(u(10.))
                    .text_size(u(13.))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child("Leave empty to check every category."),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(u(8.))
                    .children(upd_include_rows),
            );
        let upd_exclude = self.store.read(cx).prefs().library_update_exclude.clone();
        let upd_exclude_rows: Vec<_> = all_cats
            .iter()
            .map(|(order, name)| {
                let (order, on, store) = (*order, upd_exclude.contains(order), self.store.clone());
                small_button(cat_id("upd-exclude", order), name.clone(), on).on_click(
                    move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                match p.library_update_exclude.iter().position(|o| *o == order) {
                                    Some(i) => _ = p.library_update_exclude.remove(i),
                                    None => p.library_update_exclude.push(order),
                                }
                            })
                        })
                    },
                )
            })
            .collect();
        let upd_exclude_cats = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(u(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Skip categories"),
            )
            .child(
                div()
                    .pt(u(2.))
                    .pb(u(10.))
                    .text_size(u(13.))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child("Series in a chosen category are never checked."),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(u(8.))
                    .children(upd_exclude_rows),
            );
        let (auto_dl_on, bg_skip_busy) = {
            let p = self.store.read(cx).prefs();
            (p.auto_download, p.background_skip_busy)
        };
        let bg_flatpak = crate::background::is_flatpak();
        let bg_enabled = self.bg_timer_enabled == Some(true);
        let bg_status = crate::background::read_status(&crate::data_dir());
        let bg_status_line = bg_status.map(|st| {
            let when = crate::store::ago(st.last_run_at, crate::store::now_ms());
            if !st.note.is_empty() {
                format!("Last run {when} · {}", st.note)
            } else {
                format!(
                    "Last run {when} · checked {}, updated {}, downloaded {}",
                    st.checked, st.updated, st.downloaded
                )
            }
        });
        let bg_controls: gpui::AnyElement = if bg_flatpak {
            div()
                .flex_none()
                .flex()
                .gap(u(6.))
                .child(
                    small_button(
                        "bg-write-units",
                        if self.bg_units_written { "Update files" } else { "Write service files" },
                        self.bg_units_written,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        match crate::background::write_unit_files() {
                            Ok(dir) => {
                                this.bg_units_written = true;
                                this.bg_service_note = format!(
                                    "Wrote unit files to {}. Run the command below in a host terminal to enable.",
                                    dir.display()
                                );
                            }
                            Err(e) => this.bg_service_note = e,
                        }
                        cx.notify();
                    })),
                )
                .when(self.bg_units_written, |d| {
                    d.child(small_button("bg-remove-units", "Remove files", false).on_click(cx.listener(|this, _, _, cx| {
                        match crate::background::remove_unit_files() {
                            Ok(()) => {
                                this.bg_units_written = false;
                                this.bg_service_note = format!("Removed unit files. To disable an active timer, run: {}", crate::background::DISABLE_CMD);
                            }
                            Err(e) => this.bg_service_note = e,
                        }
                        cx.notify();
                    })))
                })
                .into_any_element()
        } else {
            div()
                .flex_none()
                .flex()
                .gap(u(6.))
                .child(
                    small_button("bg-native-off", "Off", !bg_enabled).on_click(cx.listener(
                        |this, _, _, cx| {
                            match crate::background::disable_native() {
                                Ok(()) => {
                                    this.bg_service_note = "Disabled background service".into()
                                }
                                Err(e) => this.bg_service_note = e,
                            }
                            this.bg_units_written = crate::background::unit_files_exist();
                            this.bg_timer_enabled = crate::background::is_timer_enabled_native();
                            cx.notify();
                        },
                    )),
                )
                .child(
                    small_button("bg-native-on", "On", bg_enabled).on_click(cx.listener(
                        |this, _, _, cx| {
                            match crate::background::enable_native() {
                                Ok(()) => {
                                    this.bg_service_note =
                                        "Enabled background service (hourly check)".into()
                                }
                                Err(e) => this.bg_service_note = e,
                            }
                            this.bg_units_written = crate::background::unit_files_exist();
                            this.bg_timer_enabled = crate::background::is_timer_enabled_native();
                            cx.notify();
                        },
                    )),
                )
                .when(bg_enabled, |d| {
                    d.child(
                        small_button("bg-run-now", "Run now", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                match crate::background::start_native_now() {
                                    Ok(()) => {
                                        this.bg_service_note =
                                            "Started background update check".into()
                                    }
                                    Err(e) => this.bg_service_note = e,
                                }
                                cx.notify();
                            },
                        )),
                    )
                })
                .into_any_element()
        };
        let show_enable_cmd = bg_flatpak || (self.bg_units_written && !bg_enabled);
        let bg_service_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Background service"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "Checks for new chapters and runs auto-downloads between sessions via systemd (works in Steam Gaming Mode). Uses your Library updates and Downloads settings.",
                            )),
                    )
                    .child(bg_controls),
            )
            .when_some(bg_status_line, |d, line| {
                d.child(div().font_family(crate::fonts::mono()).text_size(u(12.)).text_color(rgb(crate::theme().on_surface_faint)).child(line))
            })
            .when(!auto_dl_on && (self.bg_units_written || bg_enabled), |d| {
                d.child(div().text_size(u(12.)).text_color(rgb(crate::theme().on_surface_variant)).child("Auto-download is off (background service checks for new chapters only)."))
            })
            .when(!self.bg_service_note.is_empty(), |d| {
                d.child(div().text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(self.bg_service_note.clone()))
            })
            .when(show_enable_cmd, |d| {
                d.child(
                    div()
                        .w_full()
                        .px(u(10.))
                        .py(u(8.))
                        .rounded(u(8.))
                        .border_1()
                        .border_color(rgb(crate::theme().outline_variant))
                        .bg(rgb(crate::theme().surface_container_high))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(u(10.))
                        .child(div().flex_1().min_w_0().font_family(crate::fonts::mono()).text_size(u(12.)).text_color(rgb(crate::theme().on_surface)).child(crate::background::ENABLE_CMD))
                        .child(small_button("bg-copy-cmd", "Copy", false).on_click(cx.listener(|this, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(crate::background::ENABLE_CMD.to_string()));
                            this.bg_service_note = "Copied enable command".into();
                            cx.notify();
                        }))),
                )
            })
            .when(bg_flatpak && self.bg_units_written, |d| {
                d.child(div().font_family(crate::fonts::mono()).text_size(u(12.)).text_color(rgb(crate::theme().on_surface_faint)).child(format!("To disable: {}", crate::background::DISABLE_CMD)))
            });
        let bg_busy_chip =
            |id: &'static str, label: &'static str, on: bool, store: Entity<Store>| {
                small_button(id, label, bg_skip_busy == on).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.background_skip_busy = on)
                    })
                })
            };
        let bg_skip_busy_row = row(
            "Pause while gaming",
            "Skip background checks when CPU load is high (for example during a game) and retry on the next hourly tick.".into(),
            div()
                .child(bg_busy_chip("bg-busy-off", "Off", false, self.store.clone()))
                .child(bg_busy_chip("bg-busy-on", "On", true, self.store.clone())),
        );
        let nsfw = self.store.read(cx).prefs().nsfw;
        let toggle = |id: &'static str,
                      title: &'static str,
                      note: &'static str,
                      on: bool,
                      locked: bool,
                      nested: bool,
                      flip: fn(&mut crate::store::Nsfw),
                      store: Entity<Store>| {
            let row = checkbox(id, title, note, on, locked, nested);
            if locked {
                row
            } else {
                row.on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| flip(&mut p.nsfw)))
                })
            }
        };
        let parts: [(
            &'static str,
            &'static str,
            &'static str,
            crate::store::Area,
            fn(&mut crate::store::Nsfw),
        ); 7] = [
            (
                "nsfw-library",
                "Library",
                "",
                crate::store::Area::Library,
                |n| n.library = !n.library,
            ),
            (
                "nsfw-updates",
                "Updates",
                "",
                crate::store::Area::Updates,
                |n| n.updates = !n.updates,
            ),
            (
                "nsfw-history",
                "History",
                "and Continue reading",
                crate::store::Area::History,
                |n| n.history = !n.history,
            ),
            (
                "nsfw-bookmarks",
                "Bookmarks",
                "",
                crate::store::Area::Bookmarks,
                |n| n.bookmarks = !n.bookmarks,
            ),
            (
                "nsfw-downloaded",
                "Downloaded",
                "",
                crate::store::Area::Downloaded,
                |n| n.downloaded = !n.downloaded,
            ),
            (
                "nsfw-sources",
                "Sources",
                "sidebar, Browse, search and palette",
                crate::store::Area::Sources,
                |n| n.sources = !n.sources,
            ),
            (
                "nsfw-extensions",
                "Installed extensions",
                "",
                crate::store::Area::Extensions,
                |n| n.extensions = !n.extensions,
            ),
        ];
        let content_filter = self.store.read(cx).prefs().content_filter;
        let content_filter_installed = self.store.read(cx).prefs().content_filter_installed;
        let content_chip = |id: &'static str,
                            label: &'static str,
                            mode: crate::store::ContentFilter,
                            store: Entity<Store>| {
            small_button(id, label, content_filter == mode).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.content_filter = mode))
            })
        };
        let content_installed_chip = |id: &'static str,
                                      label: &'static str,
                                      val: bool,
                                      store: Entity<Store>| {
            small_button(id, label, content_filter_installed == val).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.content_filter_installed = val)
                })
            })
        };
        let nsfw_rows = div()
            .w_full()
            .py(u(10.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .child(
                div()
                    .pb(u(12.))
                    .mb(u(10.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Content filter"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Choose Safe only, Safe + Mixed, or All (18+) extensions in the Extensions catalog.")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .gap(u(6.))
                            .child(content_chip("content-safe", "Safe only", crate::store::ContentFilter::Safe, self.store.clone()))
                            .child(content_chip("content-mixed", "Safe + Mixed", crate::store::ContentFilter::Mixed, self.store.clone()))
                            .child(content_chip("content-all", "All (18+)", crate::store::ContentFilter::All, self.store.clone())),
                    ),
            )
            .child(
                div()
                    .pb(u(12.))
                    .mb(u(10.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Apply content filter to installed"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Also hide already-installed sources and extensions blocked by the content filter above.")),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .gap(u(6.))
                            .child(content_installed_chip("content-inst-off", "Off", false, self.store.clone()))
                            .child(content_installed_chip("content-inst-on", "On", true, self.store.clone())),
                    ),
            )
            .child(toggle("nsfw-all", "Hide all NSFW", "Everything from sources the extension repos flag as 18+, in every place below.", nsfw.all, false, false, |n| n.all = !n.all, self.store.clone()))
            .child(
                div()
                    .ml(u(9.))
                    .mb(u(6.))
                    .pl(u(20.))
                    .border_l_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .flex_col()
                    .children(parts.map(|(id, title, note, area, flip)| toggle(id, title, note, nsfw.get(area), nsfw.all, true, flip, self.store.clone()))),
            )
            .child(
                div().mt(u(4.)).pt(u(10.)).border_t_1().border_color(rgb(crate::theme().outline_variant)).child(toggle(
                    "nsfw-mixed",
                    "Include mixed sources",
                    "Extensions that offer 18+ sources next to regular ones, like MangaDex, can't be split, so the whole extension counts.",
                    nsfw.mixed,
                    false,
                    false,
                    |n| n.mixed = !n.mixed,
                    self.store.clone(),
                )),
            );
        let marked = self.store.read(cx).prefs().nsfw_categories.clone();
        let category_rows: Vec<_> = all_cats
            .iter()
            .map(|(order, name)| {
                let (order, on, store) = (*order, marked.contains(order), self.store.clone());
                small_button(cat_id("nsfw-category", order), name.clone(), on)
                    .when(on, |d| d.border_color(rgb(crate::theme().primary)))
                    .on_click(move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                match p.nsfw_categories.iter().position(|o| *o == order) {
                                    Some(i) => _ = p.nsfw_categories.remove(i),
                                    None => p.nsfw_categories.push(order),
                                }
                            })
                        })
                    })
            })
            .collect();
        let nsfw_categories = div()
            .w_full()
            .py(u(10.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("NSFW categories"))
            .child(div().pt(u(2.)).pb(u(10.)).text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Series in a highlighted category are hidden wherever the options above hide NSFW, and the category's tab leaves the Library."))
            .child(div().flex().flex_wrap().gap(u(8.)).children(category_rows));
        let nsfw_note = div().pt(u(8.)).text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Based on the content warning each extension repo gives its extensions. A source the repo doesn't flag isn't hidden.");
        let sys_dark = crate::theme::system_dark(window);
        self.last_sys_dark = sys_dark;
        let entity = cx.entity();
        let last_preset = self.last_preset;
        let prefs = self.store.read(cx).prefs().clone();
        let current = (
            prefs.vertical_reader,
            prefs.right_to_left && !prefs.vertical_reader,
        );
        let mode_chip =
            |id: &'static str, label: &'static str, value: (bool, bool), store: Entity<Store>| {
                small_button(id, label, current == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| {
                            p.vertical_reader = value.0;
                            if !value.0 {
                                p.right_to_left = value.1;
                            }
                        })
                    })
                })
            };
        let theme_mode = prefs.theme_mode;
        let mode_btn = |id: &'static str, label: &'static str, value: crate::store::ThemeMode| {
            let entity = entity.clone();
            small_button(id, label, theme_mode == value).on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    this.store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.theme_mode = value);
                        crate::theme::apply(&s.prefs(), crate::theme::system_dark(window));
                    });
                    this.sync_all_custom_slots(crate::theme::is_dark(), true, cx);
                });
                window.refresh();
            })
        };
        let theme_mode_row = div()
            .w_full()
            .py(u(14.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Theme mode"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Follow the desktop appearance, or keep light or dark."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(mode_btn(
                        "theme-system",
                        "System",
                        crate::store::ThemeMode::System,
                    ))
                    .child(mode_btn(
                        "theme-light",
                        "Light",
                        crate::store::ThemeMode::Light,
                    ))
                    .child(mode_btn(
                        "theme-dark",
                        "Dark",
                        crate::store::ThemeMode::Dark,
                    )),
            );
        let active_theme_id = crate::theme::active_id(&prefs.app_theme);
        let theme_card = |i: usize, id: &'static str, name: &'static str, p: crate::Theme| {
            let selected = active_theme_id == id;
            let entity = entity.clone();
            let mini_card = |badge_bg: u32, badge_fg: u32| {
                div()
                    .flex_1()
                    .h_full()
                    .rounded(u(5.))
                    .bg(rgb(p.surface_container_high))
                    .p(u(4.))
                    .child(
                        div()
                            .w(u(15.))
                            .h(u(9.))
                            .rounded(u(2.5))
                            .bg(rgb(badge_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().w(u(6.)).h(u(2.5)).rounded(u(1.)).bg(rgb(badge_fg))),
                    )
            };
            div()
                .id(("app-theme", i))
                .w(u(184.))
                .flex()
                .flex_col()
                .items_center()
                .gap(u(6.))
                .cursor_pointer()
                .on_click(move |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        let prev = crate::theme::active_id(&this.store.read(cx).prefs().app_theme);
                        if id == "custom" {
                            if prev != "custom" {
                                this.last_preset = prev;
                            }
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| {
                                    if prev != "custom"
                                        && (p.custom_theme.is_empty()
                                            || p.custom_theme.is_uniform_preset())
                                    {
                                        p.custom_theme.seed_from(prev);
                                    }
                                    p.app_theme = id.to_string();
                                });
                                crate::theme::apply(&s.prefs(), crate::theme::system_dark(window));
                            });
                            this.sync_all_custom_slots(crate::theme::is_dark(), false, cx);
                        } else {
                            this.last_preset = id;
                            this.store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.app_theme = id.to_string());
                                crate::theme::apply(&s.prefs(), crate::theme::system_dark(window));
                            });
                        }
                    });
                    window.refresh();
                })
                .child(
                    div()
                        .w(u(184.))
                        .h(u(116.))
                        .rounded(u(12.))
                        .p(u(3.))
                        .when(selected, |d| {
                            d.border_2().border_color(rgb(crate::theme().primary))
                        })
                        .when(!selected, |d| {
                            d.border_1()
                                .border_color(rgb(crate::theme().outline_variant))
                        })
                        .child(
                            div()
                                .size_full()
                                .rounded(u(8.))
                                .overflow_hidden()
                                .bg(rgb(p.background))
                                .flex()
                                .flex_row()
                                .child(
                                    div()
                                        .w(u(34.))
                                        .h_full()
                                        .bg(rgb(p.surface_container))
                                        .border_r_1()
                                        .border_color(rgb(p.outline_variant))
                                        .py(u(8.))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(u(6.))
                                        .child(div().size(u(7.)).rounded(u(3.5)).bg(rgb(p.primary)))
                                        .child(
                                            div()
                                                .w(u(22.))
                                                .h(u(12.))
                                                .rounded(u(6.))
                                                .bg(rgb(p.secondary_container))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    div()
                                                        .size(u(4.5))
                                                        .rounded(u(2.25))
                                                        .bg(rgb(p.on_secondary_container)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .size(u(4.5))
                                                .rounded(u(2.25))
                                                .bg(rgb(p.on_surface_variant)),
                                        )
                                        .child(
                                            div()
                                                .size(u(4.5))
                                                .rounded(u(2.25))
                                                .bg(rgb(p.on_surface_variant)),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .h_full()
                                        .p(u(8.))
                                        .flex()
                                        .flex_col()
                                        .gap(u(7.))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .w(u(44.))
                                                        .h(u(6.))
                                                        .rounded(u(3.))
                                                        .bg(rgb(p.on_surface)),
                                                )
                                                .child(
                                                    div()
                                                        .w(u(16.))
                                                        .h(u(6.))
                                                        .rounded(u(3.))
                                                        .bg(rgb(p.primary)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_h_0()
                                                .flex()
                                                .gap(u(6.))
                                                .child(mini_card(p.secondary, p.on_secondary))
                                                .child(mini_card(p.tertiary, p.on_tertiary))
                                                .child(mini_card(p.secondary, p.on_secondary)),
                                        ),
                                ),
                        ),
                )
                .child(
                    div()
                        .text_size(u(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(if selected {
                            crate::theme().primary
                        } else {
                            crate::theme().on_surface_variant
                        }))
                        .child(name),
                )
        };
        let mut custom_preview_prefs = prefs.clone();
        if active_theme_id != "custom"
            && (custom_preview_prefs.custom_theme.is_empty()
                || custom_preview_prefs.custom_theme.is_uniform_preset())
        {
            custom_preview_prefs.custom_theme.seed_from(active_theme_id);
        }
        custom_preview_prefs.app_theme = "custom".into();
        let custom_preview = crate::theme::resolve_prefs(&custom_preview_prefs, sys_dark).0;
        let mut theme_previews: Vec<_> = crate::theme::THEMES
            .iter()
            .enumerate()
            .map(|(i, info)| {
                let p =
                    crate::theme::resolve(info.id, prefs.theme_mode, sys_dark, prefs.pure_black).0;
                theme_card(i, info.id, info.name, p)
            })
            .collect();
        theme_previews.push(theme_card(
            crate::theme::THEMES.len(),
            "custom",
            "Custom",
            custom_preview,
        ));
        let theme_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Theme"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Color scheme used across the app."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(u(12.))
                    .children(theme_previews),
            );
        let base_fallback = if crate::theme::parse_hex(&prefs.custom_theme.base).is_some() {
            "default"
        } else {
            crate::theme::active_id(&prefs.custom_theme.base)
        };
        let active_dark = crate::theme::is_dark();
        let copy_entity = entity.clone();
        let custom_toolbar = div()
            .w_full()
            .pt(u(12.))
            .pb(u(4.))
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .text_size(u(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child("Customize elements from a preset, hex code, or color wheel"),
            )
            .child(
                small_button(
                    "custom-copy-preset",
                    format!("Copy from {}", crate::theme::theme_name(last_preset)),
                    false,
                )
                .on_click(move |_, window, cx| {
                    copy_entity.update(cx, |this, cx| {
                        this.store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| p.custom_theme.seed_from(last_preset));
                            crate::theme::apply(&s.prefs(), crate::theme::system_dark(window));
                        });
                        this.sync_all_custom_slots(crate::theme::is_dark(), false, cx);
                    });
                    window.refresh();
                }),
            );
        let element_row = |row_ix: usize,
                           title: &'static str,
                           note: &'static str,
                           selected_id: &'static str,
                           swatch: fn(crate::Theme) -> u32| {
            let raw_val = prefs.custom_theme.slot(row_ix);
            let is_hex = crate::theme::parse_hex(raw_val).is_some();
            let slot_rgb = crate::theme::custom_slot_rgb(&prefs.custom_theme, row_ix, active_dark);
            let wheel_open = self.custom_wheel_open == Some(row_ix);
            let wheel_toggle_entity = entity.clone();
            let wheel_btn = div()
                .id(("custom-wheel-btn", row_ix))
                .h(u(30.))
                .px(u(10.))
                .rounded(u(15.))
                .flex()
                .items_center()
                .gap(u(6.))
                .cursor_pointer()
                .text_size(u(12.))
                .border_1()
                .when(wheel_open || is_hex, |d| {
                    d.bg(rgb(crate::theme().secondary_container))
                        .border_color(rgb(crate::theme().primary))
                        .text_color(rgb(crate::theme().on_secondary_container))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!wheel_open && !is_hex, |d| {
                    d.border_color(rgb(crate::theme().outline))
                        .text_color(rgb(crate::theme().on_surface_variant))
                        .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                })
                .on_click(move |_, _, cx| {
                    wheel_toggle_entity.update(cx, |this, cx| {
                        if this.custom_wheel_open == Some(row_ix) {
                            this.custom_wheel_open = None;
                        } else {
                            let cur = crate::theme::hsv_to_rgb(
                                this.custom_wheel_hsv[row_ix].0,
                                this.custom_wheel_hsv[row_ix].1,
                                this.custom_wheel_hsv[row_ix].2,
                            );
                            if cur != slot_rgb {
                                this.custom_wheel_hsv[row_ix] = crate::theme::rgb_to_hsv(slot_rgb);
                            }
                            this.custom_wheel_open = Some(row_ix);
                        }
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .size(u(12.))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(crate::theme().outline))
                        .bg(rgb(slot_rgb)),
                )
                .child("Color wheel");
            let wheel_panel = wheel_open.then(|| {
                let (h, s, v) = self.custom_wheel_hsv[row_ix];
                let rad = h.to_radians();
                let nx = 0.5 + 0.5 * s * rad.cos();
                let ny = 0.5 + 0.5 * s * rad.sin();
                let drag_state = self.wheel_drag.clone();
                let drag_entity = entity.clone();
                let hit = canvas(|_, _, _| (), move |bounds, _, window, _| {
                    let act = drag_state.clone();
                    let ent = drag_entity.clone();
                    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Left && bounds.contains(&ev.position) {
                            cx.stop_propagation();
                            act.set(Some(row_ix));
                            let (nh, ns) = wheel_hs(ev.position, bounds);
                            ent.update(cx, |this, cx| {
                                let cur_v = this.custom_wheel_hsv[row_ix].2;
                                this.apply_custom_hsv(row_ix, nh, ns, cur_v, window, cx);
                            });
                        }
                    });
                    let act = drag_state.clone();
                    let ent = drag_entity.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && ev.pressed_button == Some(MouseButton::Left) && act.get() == Some(row_ix) {
                            let (nh, ns) = wheel_hs(ev.position, bounds);
                            ent.update(cx, |this, cx| {
                                let cur_v = this.custom_wheel_hsv[row_ix].2;
                                this.apply_custom_hsv(row_ix, nh, ns, cur_v, window, cx);
                            });
                        }
                    });
                    let act = drag_state.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Left && act.get() == Some(row_ix) {
                            act.set(None);
                            cx.stop_propagation();
                        }
                    });
                    let act = drag_state;
                    let ent = drag_entity;
                    window.on_mouse_event(move |ev: &TouchDragEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            match ev.phase {
                                TouchPhase::Started if bounds.contains(&ev.start_position) => {
                                    window.prevent_default();
                                    cx.stop_propagation();
                                    act.set(Some(row_ix));
                                    let (nh, ns) = wheel_hs(ev.position, bounds);
                                    ent.update(cx, |this, cx| {
                                        let cur_v = this.custom_wheel_hsv[row_ix].2;
                                        this.apply_custom_hsv(row_ix, nh, ns, cur_v, window, cx);
                                    });
                                }
                                TouchPhase::Moved if act.get() == Some(row_ix) => {
                                    cx.stop_propagation();
                                    let (nh, ns) = wheel_hs(ev.position, bounds);
                                    ent.update(cx, |this, cx| {
                                        let cur_v = this.custom_wheel_hsv[row_ix].2;
                                        this.apply_custom_hsv(row_ix, nh, ns, cur_v, window, cx);
                                    });
                                }
                                TouchPhase::Ended | TouchPhase::Cancelled if act.get() == Some(row_ix) => {
                                    act.set(None);
                                    cx.stop_propagation();
                                }
                                _ => {}
                            }
                        }
                    });
                })
                .absolute()
                .top_0()
                .left_0()
                .size_full();
                let val_pct = (v * 100.0).round() as i32;
                let slider_entity = entity.clone();
                let val_slider = crate::slider::slider(
                    "custom-wheel-val",
                    "Brightness",
                    val_pct,
                    0,
                    100,
                    false,
                    crate::theme().primary,
                    format!("{val_pct}%"),
                    self.slider_drag.clone(),
                    Rc::new(move |next, window, cx| {
                        slider_entity.update(cx, |this, cx| {
                            let (ch, cs, _) = this.custom_wheel_hsv[row_ix];
                            this.apply_custom_hsv(row_ix, ch, cs, next as f32 / 100.0, window, cx);
                        });
                    }),
                    None,
                );
                let shade_alpha = ((1.0 - v).clamp(0.0, 1.0) * 255.0).round() as u8;
                let (r, g, b) = ((slot_rgb >> 16) & 0xFF, (slot_rgb >> 8) & 0xFF, slot_rgb & 0xFF);
                div()
                    .w_full()
                    .p(u(12.))
                    .rounded(u(10.))
                    .bg(rgb(crate::theme().surface_container))
                    .border_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(u(16.))
                    .child(
                        div()
                            .id(("custom-wheel-pad", row_ix))
                            .relative()
                            .flex_none()
                            .size(u(160.))
                            .rounded_full()
                            .cursor_pointer()
                            .on_click(|_, _, cx| cx.stop_propagation())
                            .child(img(color_wheel_image()).size_full().rounded_full())
                            .when(shade_alpha > 0, |d| d.child(div().absolute().inset_0().rounded_full().bg(crate::theme::with_alpha(0x000000, shade_alpha))))
                            .child(
                                div()
                                    .absolute()
                                    .left(relative(nx))
                                    .top(relative(ny))
                                    .ml(u(-7.))
                                    .mt(u(-7.))
                                    .size(u(14.))
                                    .rounded_full()
                                    .bg(rgb(slot_rgb))
                                    .border_2()
                                    .border_color(rgb(crate::theme::contrast_fg(slot_rgb))),
                            )
                            .child(hit),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(200.))
                            .flex()
                            .flex_col()
                            .gap(u(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(u(10.))
                                    .child(div().size(u(34.)).rounded(u(8.)).border_1().border_color(rgb(crate::theme().outline)).bg(rgb(slot_rgb)))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(u(2.))
                                            .child(div().font_family(fonts::mono()).text_size(u(13.)).font_weight(FontWeight::SEMIBOLD).child(crate::theme::format_hex(slot_rgb)))
                                            .child(div().font_family(fonts::mono()).text_size(u(11.)).text_color(rgb(crate::theme().on_surface_faint)).child(format!("R {r} · G {g} · B {b}"))),
                                    ),
                            )
                            .child(val_slider)
                            .child(div().text_size(u(12.)).text_color(rgb(crate::theme().on_surface_variant)).child("Drag the wheel for hue and saturation, adjust brightness, or type a #RRGGBB hex color.")),
                    )
            });
            let chips: Vec<_> = crate::theme::THEMES
                .iter()
                .enumerate()
                .map(|(ti, info)| {
                    let t = crate::theme::resolve(
                        info.id,
                        prefs.theme_mode,
                        sys_dark,
                        prefs.pure_black,
                    )
                    .0;
                    let on = !is_hex && selected_id == info.id;
                    let tid = info.id;
                    let chip_entity = entity.clone();
                    div()
                        .id(("custom-el", row_ix * 64 + ti))
                        .h(u(30.))
                        .px(u(10.))
                        .rounded(u(15.))
                        .flex()
                        .items_center()
                        .gap(u(6.))
                        .cursor_pointer()
                        .text_size(u(12.))
                        .border_1()
                        .when(on, |d| {
                            d.bg(rgb(crate::theme().secondary_container))
                                .border_color(rgb(crate::theme().primary))
                                .text_color(rgb(crate::theme().on_secondary_container))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!on, |d| {
                            d.border_color(rgb(crate::theme().outline))
                                .text_color(rgb(crate::theme().on_surface_variant))
                                .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                        })
                        .on_click(move |_, window, cx| {
                            chip_entity.update(cx, |this, cx| {
                                this.store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| {
                                        p.custom_theme.set_slot(row_ix, tid.into())
                                    });
                                    crate::theme::apply(
                                        &s.prefs(),
                                        crate::theme::system_dark(window),
                                    );
                                });
                                let rgb = crate::theme::custom_slot_rgb(
                                    &this.store.read(cx).prefs().custom_theme,
                                    row_ix,
                                    crate::theme::is_dark(),
                                );
                                this.sync_custom_slot(row_ix, rgb, cx);
                            });
                            window.refresh();
                        })
                        .child(
                            div()
                                .size(u(10.))
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(crate::theme().outline))
                                .bg(rgb(swatch(t))),
                        )
                        .child(info.name)
                })
                .collect();
            div()
                .w_full()
                .py(u(14.))
                .border_b_1()
                .border_color(rgb(crate::theme().outline_variant))
                .flex()
                .flex_col()
                .gap(u(10.))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w(u(220.))
                                .flex()
                                .flex_col()
                                .gap(u(4.))
                                .child(
                                    div()
                                        .text_size(u(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(u(13.))
                                        .text_color(rgb(crate::theme().on_surface_variant))
                                        .child(note),
                                ),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(u(8.))
                                .child(wheel_btn)
                                .child(div().w(u(108.)).child(self.custom_hex[row_ix].clone())),
                        ),
                )
                .when_some(wheel_panel, |d, panel| d.child(panel))
                .child(div().flex().flex_wrap().gap(u(6.)).children(chips))
        };
        let pick_id = |s: &str| {
            if s.is_empty() || crate::theme::parse_hex(s).is_some() {
                base_fallback
            } else {
                crate::theme::active_id(s)
            }
        };
        let custom_elements = div()
            .flex()
            .flex_col()
            .child(custom_toolbar)
            .child(element_row(
                0,
                "Surfaces & text",
                "Background, rail, panels, and typography.",
                base_fallback,
                |t| t.background,
            ))
            .child(element_row(
                1,
                "Primary accent",
                "Active tabs, links, buttons, and focus outlines.",
                pick_id(&prefs.custom_theme.primary),
                |t| t.primary,
            ))
            .child(element_row(
                2,
                "Nav pill & active chips",
                "Selected sidebar item and toggled chips.",
                pick_id(&prefs.custom_theme.container),
                |t| t.secondary_container,
            ))
            .child(element_row(
                3,
                "Unread & download badges",
                "Cover count pills across Library and Browse.",
                pick_id(&prefs.custom_theme.badges),
                |t| t.secondary,
            ));
        let pure_black = prefs.pure_black;
        let pure_btn = |id: &'static str, label: &'static str, value: bool| {
            let entity = entity.clone();
            small_button(id, label, pure_black == value).on_click(move |_, window, cx| {
                entity.update(cx, |this, cx| {
                    this.store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.pure_black = value);
                        crate::theme::apply(&s.prefs(), crate::theme::system_dark(window));
                    });
                    this.sync_all_custom_slots(crate::theme::is_dark(), true, cx);
                });
                window.refresh();
            })
        };
        let pure_black_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Pure black"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Use pure black surfaces in dark mode."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(pure_btn("black-off", "Off", false))
                    .child(pure_btn("black-on", "On", true)),
            );
        let density = prefs.density;
        let density_btn = |id: &'static str,
                           label: &'static str,
                           value: crate::store::Density,
                           store: Entity<Store>| {
            small_button(id, label, density == value).on_click(move |_, window, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.density = value);
                    crate::set_density(value);
                    crate::set_sidebar_width(if s.prefs().sidebar_collapsed {
                        crate::sidebar_narrow()
                    } else {
                        crate::sidebar_wide()
                    });
                });
                window.refresh();
            })
        };
        let sidebar_icon_btn = |id: &'static str,
                                label: &'static str,
                                value: bool,
                                store: Entity<Store>| {
            small_button(id, label, prefs.sidebar_icons == value).on_click(move |_, window, cx| {
                store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.sidebar_icons = value));
                window.refresh();
            })
        };
        let density_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Density"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Spacing, layout, and hit target size across the interface."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(density_btn(
                        "density-touch",
                        "Touch",
                        crate::store::Density::Touch,
                        self.store.clone(),
                    ))
                    .child(density_btn(
                        "density-touch7",
                        "7\" Touch",
                        crate::store::Density::Touch7,
                        self.store.clone(),
                    ))
                    .child(density_btn(
                        "density-classic",
                        "Classic",
                        crate::store::Density::Classic,
                        self.store.clone(),
                    )),
            );
        let scale_pct = (crate::ui_scale() * 100.).round() as i32;
        let ui_scale_down = {
            let store = self.store.clone();
            small_button("ui-scale-down", "−", false).on_click(move |_, window, cx| {
                crate::set_ui_scale(crate::ui_scale() - 0.1);
                let z = crate::ui_scale();
                store.update(cx, |s, cx| s.set_zoom(z, cx));
                window.refresh();
            })
        };
        let ui_scale_reset = {
            let store = self.store.clone();
            small_button("ui-scale-reset", format!("{scale_pct}%"), scale_pct != 100)
                .tooltip(|_, cx| {
                    cx.new(|_| crate::Tip("Reset UI scale to 100%".into()))
                        .into()
                })
                .on_click(move |_, window, cx| {
                    crate::set_ui_scale(1.0);
                    store.update(cx, |s, cx| s.set_zoom(1.0, cx));
                    window.refresh();
                })
        };
        let ui_scale_up = {
            let store = self.store.clone();
            small_button("ui-scale-up", "+", false).on_click(move |_, window, cx| {
                crate::set_ui_scale(crate::ui_scale() + 0.1);
                let z = crate::ui_scale();
                store.update(cx, |s, cx| s.set_zoom(z, cx));
                window.refresh();
            })
        };
        let ui_scale_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("UI scale"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Adjust interface text and control size. Reader pages are unaffected.")),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(u(6.))
                    .child(ui_scale_down)
                    .child(ui_scale_reset)
                    .child(ui_scale_up),
            );
        let sidebar_icons_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Sidebar tabs"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Use icons or kanji for the sidebar's navigation labels."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(sidebar_icon_btn(
                        "nav-icons",
                        "Icons",
                        true,
                        self.store.clone(),
                    ))
                    .child(sidebar_icon_btn(
                        "nav-kanji",
                        "Kanji",
                        false,
                        self.store.clone(),
                    )),
            );
        let no_hero = prefs.hide_cover_hero;
        let cover_hero_btn =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, no_hero == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.hide_cover_hero = value))
                })
            };
        let cover_hero_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Cover backdrop"))
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Show the cover, blurred and faded, behind the top of a series page."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(cover_hero_btn("hero-off", "Off", true, self.store.clone()))
                    .child(cover_hero_btn("hero-on", "On", false, self.store.clone())),
            );
        let close_to_tray = self.store.read(cx).prefs().close_to_tray;
        let close_to_tray_btn =
            |id: &'static str, label: &'static str, on: bool, store: Entity<Store>| {
                small_button(id, label, close_to_tray == on).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.close_to_tray = on))
                })
            };
        let close_to_tray_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Close to tray"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Keep Nano-Tail running in the system tray when closing the window. Use the tray menu or Quit to exit."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(close_to_tray_btn("close-to-tray-off", "Off", false, self.store.clone()))
                    .child(close_to_tray_btn("close-to-tray-on", "On", true, self.store.clone())),
            );
        let appearance = div()
            .flex()
            .flex_col()
            .child(theme_mode_row)
            .when(crate::theme::is_dark(), |d| d.child(pure_black_row))
            .child(theme_row)
            .when(active_theme_id == "custom", |d| d.child(custom_elements))
            .child(density_row)
            .child(ui_scale_row)
            .child(sidebar_icons_row)
            .child(cover_hero_row)
            .child(close_to_tray_row);

        let reading = div()
            .w_full()
            .py(u(14.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Reading mode"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                        "How chapters open. Press V in the reader to switch between paged and vertical.",
                    )),
            )
            .child(div().flex_none().flex().gap(u(6.)).child(mode_chip("mode-ltr", "Left to right", (false, false), self.store.clone())).child(mode_chip("mode-rtl", "Right to left", (false, true), self.store.clone())).child(mode_chip("mode-vertical", "Vertical", (true, false), self.store.clone())));
        let paged_mode = !prefs.vertical_reader;
        let (page_layout_pref, invert_double) = (prefs.page_layout, prefs.invert_double_pages);
        let layout_chip = |id: &'static str,
                           label: &'static str,
                           value: crate::store::PageLayout,
                           store: Entity<Store>| {
            small_button(id, label, page_layout_pref == value).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| {
                        p.page_layout = value;
                        p.double_page = matches!(value, crate::store::PageLayout::Double);
                    })
                })
            })
        };
        let page_layout = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Page layout"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                        "Single page, side-by-side double pages, or automatic in landscape. Press D in the reader to toggle.",
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(layout_chip("layout-single", "Single", crate::store::PageLayout::Single, self.store.clone()))
                    .child(layout_chip("layout-double", "Double", crate::store::PageLayout::Double, self.store.clone()))
                    .child(layout_chip("layout-auto", "Automatic", crate::store::PageLayout::Automatic, self.store.clone())),
            );
        let gap = prefs.page_gap;
        let gap_chips: Vec<_> = crate::reader::PAGE_GAPS
            .into_iter()
            .map(|(value, label)| {
                let store = self.store.clone();
                small_button(("page-gap", value as usize), label, gap == value).on_click(
                    move |_, _, cx| {
                        store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.page_gap = value))
                    },
                )
            })
            .collect();
        let page_spacing = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Page spacing"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                        "Space between side-by-side pages in double mode and between pages in vertical mode. Press G in the reader to cycle.",
                    )),
            )
            .child(div().flex_none().flex().gap(u(6.)).children(gap_chips));
        let scrubber_pos = prefs.scrubber_position;
        let scrubber_pos_btn = |id: &'static str,
                                label: &'static str,
                                value: crate::store::ScrubberPosition,
                                store: Entity<Store>| {
            small_button(id, label, scrubber_pos == value).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.scrubber_position = value)
                })
            })
        };
        let scrubber_pos_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Scrubber position"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                        "Where the page scrubber appears in the reader. Auto uses the right edge in vertical mode.",
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(scrubber_pos_btn("scrubber-auto", "Auto", crate::store::ScrubberPosition::Auto, self.store.clone()))
                    .child(scrubber_pos_btn("scrubber-bottom", "Bottom", crate::store::ScrubberPosition::Bottom, self.store.clone()))
                    .child(scrubber_pos_btn("scrubber-left", "Left", crate::store::ScrubberPosition::Left, self.store.clone()))
                    .child(scrubber_pos_btn("scrubber-right", "Right", crate::store::ScrubberPosition::Right, self.store.clone())),
            );
        let scrubber_height = prefs.scrubber_height();
        let height_chips: Vec<_> = [
            (50u8, "50%"),
            (65, "65%"),
            (75, "75%"),
            (90, "90%"),
            (100, "100%"),
        ]
        .into_iter()
        .map(|(value, label)| {
            let store = self.store.clone();
            small_button(
                ("scrubber-height", value as usize),
                label,
                scrubber_height == value,
            )
            .on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.scrubber_height_pct = value)
                })
            })
        })
        .collect();
        let scrubber_height_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Scrubber height"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                        "Vertical edge scrubber length as a percentage of available viewport height.",
                    )),
            )
            .child(div().flex_none().flex().gap(u(6.)).children(height_chips));
        let tap_zones = prefs.tap_zones;
        let tap_zone_presets = [
            (crate::store::TapZonePreset::RightAndLeft, "Right & left"),
            (crate::store::TapZonePreset::Edge, "Edge"),
            (crate::store::TapZonePreset::LShaped, "L-shaped"),
            (crate::store::TapZonePreset::Kindle, "Kindle"),
            (crate::store::TapZonePreset::Disabled, "Disabled"),
            (crate::store::TapZonePreset::Custom, "Custom"),
        ];
        let tap_zone_chips: Vec<_> = tap_zone_presets
            .into_iter()
            .enumerate()
            .map(|(idx, (value, label))| {
                let store = self.store.clone();
                small_button(("tap-zones", idx), label, tap_zones == value).on_click(
                    move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                p.tap_zones = value;
                                p.tap_zones_seen = value == crate::store::TapZonePreset::Disabled;
                            })
                        })
                    },
                )
            })
            .collect();
        let setting_row = |title: &'static str, note: &'static str, controls: gpui::Div| {
            div()
                .w_full()
                .py(u(14.))
                .border_b_1()
                .border_color(rgb(crate::theme().outline_variant))
                .flex()
                .items_center()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .min_w(u(120.))
                        .flex()
                        .flex_col()
                        .gap(u(4.))
                        .child(
                            div()
                                .text_size(u(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(u(13.))
                                .text_color(rgb(crate::theme().on_surface_variant))
                                .child(note),
                        ),
                )
                .child(controls)
        };
        let invert_double_row = setting_row(
            "Invert double pages",
            "Swap left and right order within side-by-side double-page spreads.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("inv-double", i), label, invert_double == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.invert_double_pages = on)
                                })
                            },
                        )
                    }),
            ),
        );
        let tap_zones_row = setting_row(
            "Tap zones (paged)",
            "Tap regions in paged mode. Changing presets shows the guide once on next open.",
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .gap(u(6.))
                .children(tap_zone_chips),
        );
        let vert_tap_zones = prefs.vertical_tap_zones();
        let vert_tap_zone_chips: Vec<_> = tap_zone_presets
            .into_iter()
            .enumerate()
            .map(|(idx, (value, label))| {
                let store = self.store.clone();
                small_button(("vert-tap-zones", idx), label, vert_tap_zones == value).on_click(
                    move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                p.vertical_tap_zones = Some(value);
                                p.tap_zones_seen = value == crate::store::TapZonePreset::Disabled;
                            })
                        })
                    },
                )
            })
            .collect();
        let vert_tap_zones_row = setting_row(
            "Tap zones (long strip)",
            "Tap regions when reading in vertical long strip mode.",
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .gap(u(6.))
                .children(vert_tap_zone_chips),
        );
        let make_invert_row = |id_prefix: &'static str,
                               title: &'static str,
                               note: &'static str,
                               current_inv: crate::store::TapInvert,
                               paged: bool| {
            let store = self.store.clone();
            let chips = [
                (crate::store::TapInvert::None, "None"),
                (crate::store::TapInvert::Horizontal, "Horizontal"),
                (crate::store::TapInvert::Vertical, "Vertical"),
                (crate::store::TapInvert::Both, "Both"),
            ]
            .into_iter()
            .enumerate()
            .map(|(idx, (inv, label))| {
                let store = store.clone();
                small_button((id_prefix, idx), label, current_inv == inv).on_click(
                    move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                if paged {
                                    p.tap_invert = inv;
                                } else {
                                    p.vertical_tap_invert = inv;
                                }
                            })
                        })
                    },
                )
            });
            setting_row(
                title,
                note,
                div()
                    .flex_none()
                    .flex()
                    .flex_wrap()
                    .gap(u(6.))
                    .children(chips),
            )
        };
        let tap_invert_row = make_invert_row(
            "tap-inv-paged",
            "Invert tap zones (paged)",
            "Flip horizontal or vertical tap zone regions in paged mode.",
            prefs.tap_invert,
            true,
        );
        let vert_tap_invert_row = make_invert_row(
            "tap-inv-vert",
            "Invert tap zones (long strip)",
            "Flip horizontal or vertical tap zone regions in long strip mode.",
            prefs.vertical_tap_invert,
            false,
        );
        let tap_always = prefs.tap_zones_always_show;
        let tap_show_row = setting_row(
            "Show tap zones on open",
            "Briefly highlight the active tap regions whenever you open a chapter.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("tap-always", i), label, tap_always == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.tap_zones_always_show = on)
                                })
                            },
                        )
                    }),
            ),
        );
        let (crop_paged, crop_vertical) = (prefs.crop_borders_paged, prefs.crop_borders_vertical);
        let crop_row = setting_row(
            "Crop borders",
            "Trim plain white or black margins around pages.",
            div()
                .flex_none()
                .flex()
                .gap(u(6.))
                .child(small_button("crop-paged", "Paged", crop_paged).on_click({
                    let store = self.store.clone();
                    move |_, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| p.crop_borders_paged = !p.crop_borders_paged)
                        })
                    }
                }))
                .child(
                    small_button("crop-vertical", "Long strip", crop_vertical).on_click({
                        let store = self.store.clone();
                        move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| {
                                    p.crop_borders_vertical = !p.crop_borders_vertical
                                })
                            })
                        }
                    }),
                ),
        );
        let (split_wide, split_invert) = (prefs.split_wide_pages, prefs.split_wide_invert);
        let split_row = setting_row(
            "Split wide pages",
            "Show wide spreads one half at a time when reading in single-page mode.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("split-wide", i), label, split_wide == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.split_wide_pages = on)
                                })
                            },
                        )
                    }),
            ),
        );
        let split_invert_row = setting_row(
            "Split order",
            "Reverse which half of a split wide spread appears first.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Normal"), (true, "Inverted")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (inv, label))| {
                        let store = self.store.clone();
                        small_button(("split-order", i), label, split_invert == inv).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.split_wide_invert = inv)
                                })
                            },
                        )
                    }),
            ),
        );
        let (page_transitions, show_chapter_transition) =
            (prefs.page_transitions, prefs.show_chapter_transition);
        let page_transitions_row = setting_row(
            "Animate page transitions",
            "Slide between pages when tapping, scrolling, or turning with the keyboard.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("page-transitions", i), label, page_transitions == on)
                            .on_click(move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.page_transitions = on)
                                })
                            })
                    }),
            ),
        );
        let chapter_transition_row = setting_row(
            "Always show chapter transition",
            "Show a chapter transition card between chapters in paged mode.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(
                            ("chapter-transition", i),
                            label,
                            show_chapter_transition == on,
                        )
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.show_chapter_transition = on)
                            })
                        })
                    }),
            ),
        );
        let zoom = prefs.reader_zoom.unwrap_or(1.);
        let zoom_chips: Vec<_> = crate::reader::ZOOMS
            .into_iter()
            .map(|percent| {
                let (store, value) = (self.store.clone(), percent as f32 / 100.);
                small_button(
                    ("reader-zoom", percent as usize),
                    format!("{percent}%"),
                    zoom == value,
                )
                .on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.reader_zoom = Some(value))
                    })
                })
            })
            .collect();
        let default_zoom = setting_row(
            "Default zoom",
            "How large pages open. Zooming in the reader is remembered for that series, and its zoom button or 0 goes back to this.",
            div().flex_none().flex().gap(u(6.)).children(zoom_chips),
        );
        let wheel = prefs.wheel_percent.unwrap_or(100);
        let wheel_chips: Vec<_> = crate::reader::WHEEL_PERCENTS
            .into_iter()
            .map(|percent| {
                let store = self.store.clone();
                small_button(
                    ("wheel-percent", percent as usize),
                    format!("{percent}%"),
                    wheel == percent,
                )
                .on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.wheel_percent = Some(percent))
                    })
                })
            })
            .collect();
        let wheel_distance = setting_row(
            "Mouse wheel distance",
            "How far one notch of the wheel scrolls in the reader. Trackpads aren't affected.",
            div().flex_none().flex().gap(u(6.)).children(wheel_chips),
        );
        let full = self.store.read(cx).prefs().reader_fullscreen;
        let full_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, full == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.reader_fullscreen = value)
                    })
                })
            };
        let fullscreen = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Fullscreen reader"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Go fullscreen when a chapter opens, and back when it closes. Press F in the reader to toggle it.")),
            )
            .child(div().flex_none().flex().gap(u(6.)).child(full_chip("full-off", "Off", false, self.store.clone())).child(full_chip("full-on", "On", true, self.store.clone())));

        let keep_on = !prefs.allow_screen_sleep;
        let awake_row = setting_row(
            "Keep screen on",
            "Prevent the display from dimming or locking while a chapter is open.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("keep-awake", i), label, keep_on == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.allow_screen_sleep = !on)
                                })
                            },
                        )
                    }),
            ),
        );

        let icon_on = self.store.read(cx).prefs().cover_source_icon;
        let icon_chip = |id: &'static str, label: &'static str, value: bool| {
            let store = self.store.clone();
            small_button(id, label, icon_on == value).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.cover_source_icon = value)
                })
            })
        };
        let source_icon_row = row(
            "Source icon on covers",
            "Show the source's icon in the bottom right of each Library cover.".into(),
            div()
                .child(icon_chip("source-icon-off", "Off", false))
                .child(icon_chip("source-icon-on", "On", true)),
        );
        let (wheel_turn, wheel_invert, wheel_sens) = {
            let p = self.store.read(cx).prefs();
            (
                p.wheel_turn_pages,
                p.wheel_turn_invert,
                p.wheel_sensitivity(),
            )
        };
        let wheel_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, wheel_turn == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.wheel_turn_pages = value))
                })
            };
        let wheel_invert_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, wheel_invert == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.wheel_turn_invert = value)
                    })
                })
            };
        let wheel_turn_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Scroll wheel turns pages"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child(
                                "In paged mode, scrolling turns pages smoothly when not zoomed in.",
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(wheel_chip(
                        "wheel-turn-off",
                        "Off",
                        false,
                        self.store.clone(),
                    ))
                    .child(wheel_chip("wheel-turn-on", "On", true, self.store.clone())),
            );
        let wheel_invert_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Invert scroll wheel direction"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child(
                                "Reverse which way scrolling turns to the next or previous page.",
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(wheel_invert_chip(
                        "wheel-invert-off",
                        "Off",
                        false,
                        self.store.clone(),
                    ))
                    .child(wheel_invert_chip(
                        "wheel-invert-on",
                        "On",
                        true,
                        self.store.clone(),
                    )),
            );
        let wheel_sens_row = div()
            .w_full()
            .py(u(12.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(6.))
            .child(crate::slider::slider(
                "set-wheel-sens",
                "Scroll wheel sensitivity",
                wheel_sens as i32,
                25,
                200,
                false,
                crate::theme().primary,
                format!("{wheel_sens}%"),
                self.slider_drag.clone(),
                {
                    let store = self.store.clone();
                    Rc::new(move |v, _, cx| {
                        let sens = v.clamp(25, 200) as u8;
                        store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.wheel_turn_sensitivity = sens));
                    })
                },
                None,
            ))
            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                "Higher turns pages with less scroll; lower requires more notches or trackpad distance.",
            ));

        let bar_pos = prefs.reader_bar_position;
        let bar_pos_btn = |id: &'static str,
                           label: &'static str,
                           value: crate::store::ReaderBarPosition,
                           store: Entity<Store>| {
            small_button(id, label, bar_pos == value).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.set_reader_bar_position(value))
                })
            })
        };
        let bar_pos_row = setting_row(
            "Bottom bar position",
            "Where the reader toolbar appears. Side positions stack it vertically with Close at the top.",
            div()
                .flex_none()
                .flex()
                .gap(u(6.))
                .child(bar_pos_btn(
                    "bar-pos-bottom",
                    "Bottom",
                    crate::store::ReaderBarPosition::Bottom,
                    self.store.clone(),
                ))
                .child(bar_pos_btn(
                    "bar-pos-top",
                    "Top",
                    crate::store::ReaderBarPosition::Top,
                    self.store.clone(),
                ))
                .child(bar_pos_btn(
                    "bar-pos-left",
                    "Left",
                    crate::store::ReaderBarPosition::Left,
                    self.store.clone(),
                ))
                .child(bar_pos_btn(
                    "bar-pos-right",
                    "Right",
                    crate::store::ReaderBarPosition::Right,
                    self.store.clone(),
                )),
        );
        let (bar_w, bar_h) = prefs.reader_bar_size();
        let (bar_w_min, bar_w_max, bar_h_min, bar_h_max) =
            crate::store::reader_bar_size_bounds(bar_pos);
        let bar_w_in_range = bar_w >= bar_w_min && bar_w <= bar_w_max;
        let bar_h_in_range = bar_h >= bar_h_min && bar_h <= bar_h_max;
        let (disp_w, disp_h) = (
            if bar_w_in_range { bar_w } else { 0 },
            if bar_h_in_range { bar_h } else { 0 },
        );
        let bar_size_row = div()
            .w_full()
            .py(u(12.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(8.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(u(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(2.))
                            .child(
                                div()
                                    .text_size(u(14.))
                                    .text_color(rgb(crate::theme().on_surface))
                                    .child("Bottom bar size"),
                            )
                            .child(
                                div()
                                    .text_size(u(13.))
                                    .text_color(rgb(crate::theme().on_surface_variant))
                                    .child(
                                        "Set a custom width × height in pixels, or leave on Auto.",
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(u(8.))
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(12.))
                                    .text_color(rgb(crate::theme().on_surface_variant))
                                    .child(crate::store::format_reader_bar_size(disp_w, disp_h)),
                            )
                            .when(disp_w > 0 || disp_h > 0, |d| {
                                let store = self.store.clone();
                                d.child(small_button("bar-size-reset", "Auto", false).on_click(
                                    move |_, _, cx| {
                                        store.update(cx, |s, cx| {
                                            s.edit_prefs(cx, |p| p.reset_reader_bar_size())
                                        })
                                    },
                                ))
                            }),
                    ),
            )
            .child(crate::slider::slider(
                "set-bar-w",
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
                {
                    let store = self.store.clone();
                    Rc::new(move |v, _, cx| {
                        let snapped =
                            crate::store::snap_reader_bar_width(v).clamp(bar_w_min, bar_w_max);
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| p.set_reader_bar_width(snapped))
                        });
                    })
                },
                None,
            ))
            .child(crate::slider::slider(
                "set-bar-h",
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
                {
                    let store = self.store.clone();
                    Rc::new(move |v, _, cx| {
                        let snapped =
                            crate::store::snap_reader_bar_height(v).clamp(bar_h_min, bar_h_max);
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| p.set_reader_bar_height(snapped))
                        });
                    })
                },
                None,
            ));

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
        let bar_row = setting_row(
            "Bottom bar",
            "Choose which quick controls appear in the reader bottom toolbar.",
            div().flex_none().flex().flex_wrap().gap(u(6.)).children(
                bar_buttons
                    .into_iter()
                    .enumerate()
                    .map(|(i, (btn, label, visible))| {
                        let store = self.store.clone();
                        small_button(("reader-bar-btn", i), label, visible).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| {
                                        if let Some(pos) =
                                            p.reader_bar_hidden.iter().position(|b| *b == btn)
                                        {
                                            p.reader_bar_hidden.remove(pos);
                                        } else {
                                            p.reader_bar_hidden.push(btn);
                                        }
                                    })
                                })
                            },
                        )
                    }),
            ),
        );

        let filter = prefs.reader_filter;
        let bool_filter_row =
            |id: &'static str,
             title: &'static str,
             note: &'static str,
             on: bool,
             f: fn(&mut crate::store::Prefs, bool)| {
                setting_row(
                    title,
                    note,
                    div().flex_none().flex().gap(u(6.)).children(
                        [(false, "Off"), (true, "On")].into_iter().enumerate().map(
                            |(i, (val, label))| {
                                let store = self.store.clone();
                                small_button((id, i), label, on == val).on_click(move |_, _, cx| {
                                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| f(p, val)))
                                })
                            },
                        ),
                    ),
                )
            };
        let brightness_enable_row = bool_filter_row(
            "filter-cb",
            "Custom brightness",
            "Adjust reader brightness from -75% (dim overlay) to +100%.",
            filter.custom_brightness,
            |p, on| p.reader_filter.custom_brightness = on,
        );
        let bright_label = if filter.brightness == 0 {
            "0%".to_string()
        } else {
            format!("{:+}%", filter.brightness)
        };
        let brightness_slider_row = div()
            .w_full()
            .py(u(10.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .child(crate::slider::slider(
                "set-bright",
                "Brightness",
                filter.brightness as i32,
                -75,
                100,
                true,
                crate::theme().primary,
                bright_label,
                self.slider_drag.clone(),
                {
                    let store = self.store.clone();
                    Rc::new(move |v, _, cx| {
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| {
                                p.reader_filter.brightness = v.clamp(-75, 100) as i8
                            })
                        });
                    })
                },
                None,
            ));
        let filter_enable_row = bool_filter_row(
            "filter-enable",
            "Color filter",
            "Apply a custom RGBA overlay or blend mode across pages while reading.",
            filter.enabled,
            |p, on| {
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
            },
        );
        let filter_presets_row = setting_row(
            "Filter presets",
            "Quick RGBA tint presets, or tune individual channels below.",
            div()
                .flex_none()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(u(6.))
                .children(
                    [
                        ("Warm", (255u8, 170u8, 68u8, 36u8)),
                        ("Sepia", (200, 150, 80, 48)),
                        ("Cool", (85, 136, 255, 30)),
                        ("Clear", (0, 0, 0, 0)),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (label, rgba))| {
                        let store = self.store.clone();
                        let cur = (filter.r, filter.g, filter.b, filter.a);
                        small_button(
                            ("filter-preset", i),
                            label,
                            cur == rgba && rgba != (0, 0, 0, 0),
                        )
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| {
                                    (
                                        p.reader_filter.r,
                                        p.reader_filter.g,
                                        p.reader_filter.b,
                                        p.reader_filter.a,
                                    ) = rgba;
                                })
                            })
                        })
                    }),
                )
                .child(
                    div()
                        .w(u(28.))
                        .h(u(24.))
                        .rounded(u(6.))
                        .border_1()
                        .border_color(rgb(crate::theme().outline))
                        .bg(gpui::rgba(
                            ((filter.r as u32) << 24)
                                | ((filter.g as u32) << 16)
                                | ((filter.b as u32) << 8)
                                | (filter.a as u32),
                        )),
                ),
        );
        let make_channel =
            |id: &'static str, label: &'static str, val: u8, accent: u32, idx: usize| {
                let store = self.store.clone();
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
                        store.update(cx, |s, cx| {
                            s.edit_prefs(cx, |p| match idx {
                                0 => p.reader_filter.r = byte,
                                1 => p.reader_filter.g = byte,
                                2 => p.reader_filter.b = byte,
                                _ => p.reader_filter.a = byte,
                            })
                        });
                    }),
                    None,
                )
            };
        let filter_rgba_row = div()
            .w_full()
            .py(u(10.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(10.))
            .child(
                div()
                    .flex()
                    .gap(u(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(make_channel("set-cf-r", "Red", filter.r, 0xE05252, 0)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(make_channel("set-cf-g", "Green", filter.g, 0x4CAF50, 1)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(u(16.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(make_channel("set-cf-b", "Blue", filter.b, 0x4B8BF5, 2)),
                    )
                    .child(div().flex_1().min_w_0().child(make_channel(
                        "set-cf-a",
                        "Alpha",
                        filter.a,
                        crate::theme().primary,
                        3,
                    ))),
            );
        let filter_blend_row = setting_row(
            "Blend mode",
            "How the RGBA filter mixes with page colors.",
            div().flex_none().flex().flex_wrap().gap(u(6.)).children(
                [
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
                    let store = self.store.clone();
                    small_button(("filter-blend", i), label, filter.blend_mode == mode).on_click(
                        move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.reader_filter.blend_mode = mode)
                            })
                        },
                    )
                }),
            ),
        );
        let grayscale_row = bool_filter_row(
            "filter-gs",
            "Grayscale",
            "Render reader pages in black and white.",
            filter.grayscale,
            |p, on| p.reader_filter.grayscale = on,
        );
        let invert_row = bool_filter_row(
            "filter-inv",
            "Invert colors",
            "Invert decoded page colors for light-on-dark reading.",
            filter.inverted,
            |p, on| p.reader_filter.inverted = on,
        );
        let reader_bg = prefs.reader_background;
        let bg_row = setting_row(
            "Reader background",
            "Canvas color behind pages while reading.",
            div().flex_none().flex().gap(u(6.)).children(
                [
                    (crate::store::ReaderBackground::Theme, "Theme"),
                    (crate::store::ReaderBackground::Black, "Black"),
                    (crate::store::ReaderBackground::Gray, "Gray"),
                    (crate::store::ReaderBackground::White, "White"),
                    (crate::store::ReaderBackground::Automatic, "Automatic"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (bg, label))| {
                    let store = self.store.clone();
                    small_button(("reader-bg", i), label, reader_bg == bg).on_click(
                        move |_, _, cx| {
                            store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.reader_background = bg))
                        },
                    )
                }),
            ),
        );
        let show_page_num = prefs.show_page_number;
        let page_num_row = setting_row(
            "Show page number",
            "Keep a small page counter visible while controls are hidden.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("show-page-num", i), label, show_page_num == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.show_page_number = on)
                                })
                            },
                        )
                    }),
            ),
        );
        let page_num_pos = prefs.page_number_position;
        let page_num_pos_row = setting_row(
            "Page number position",
            "Where the always-visible page counter appears while controls are hidden.",
            div().flex_none().flex().flex_wrap().gap(u(6.)).children(
                [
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
                    let store = self.store.clone();
                    small_button(("page-num-pos", i), label, page_num_pos == pos).on_click(
                        move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.page_number_position = pos)
                            })
                        },
                    )
                }),
            ),
        );
        let image_scale = prefs.image_scale;
        let image_scale_row = setting_row(
            "Image scale",
            "How single pages fit inside the reader window in paged mode.",
            div().flex_none().flex().flex_wrap().gap(u(6.)).children(
                [
                    (crate::store::ImageScale::FitScreen, "Fit screen"),
                    (crate::store::ImageScale::FitWidth, "Fit width"),
                    (crate::store::ImageScale::FitHeight, "Fit height"),
                    (crate::store::ImageScale::Original, "Original"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (scale, label))| {
                    let store = self.store.clone();
                    small_button(("img-scale", i), label, image_scale == scale).on_click(
                        move |_, _, cx| {
                            store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.image_scale = scale))
                        },
                    )
                }),
            ),
        );
        let zoom_start = prefs.zoom_start;
        let zoom_start_row = setting_row(
            "Zoom start position",
            "Which corner or edge to focus when turning pages while zoomed in.",
            div().flex_none().flex().flex_wrap().gap(u(6.)).children(
                [
                    (crate::store::ZoomStartPosition::Automatic, "Automatic"),
                    (crate::store::ZoomStartPosition::Left, "Left"),
                    (crate::store::ZoomStartPosition::Right, "Right"),
                    (crate::store::ZoomStartPosition::Center, "Center"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (pos, label))| {
                    let store = self.store.clone();
                    small_button(("zoom-start", i), label, zoom_start == pos).on_click(
                        move |_, _, cx| {
                            store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.zoom_start = pos))
                        },
                    )
                }),
            ),
        );
        let long_tap = prefs.long_tap_menu;
        let long_tap_row = setting_row(
            "Long tap menu",
            "Long-pressing a reader page opens the Export / Save / Set as cover menu.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("long-tap-menu", i), label, long_tap == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.long_tap_menu = on))
                            },
                        )
                    }),
            ),
        );
        let (nav_to_pan, zoom_anim_speed, preload_size, folder_per_manga, show_reading_mode) = (
            prefs.navigate_to_pan,
            prefs.double_tap_anim_speed,
            prefs.preload_size_clamped(),
            prefs.folder_per_manga,
            prefs.show_reading_mode,
        );
        let nav_to_pan_row = setting_row(
            "Navigate to pan",
            "When zoomed in, tapping or pressing turn keys pans across the page before turning.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("nav-pan", i), label, nav_to_pan == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.navigate_to_pan = on)
                                })
                            },
                        )
                    }),
            ),
        );
        let zoom_speed_row = setting_row(
            "Double-tap zoom animation speed",
            "How quickly double-tap zoom eases between zoom levels.",
            div().flex_none().flex().gap(u(6.)).children(
                [
                    (crate::store::DoubleTapAnimSpeed::Normal, "Normal"),
                    (crate::store::DoubleTapAnimSpeed::Fast, "Fast"),
                    (crate::store::DoubleTapAnimSpeed::Off, "None"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (speed, label))| {
                    let store = self.store.clone();
                    small_button(("zoom-anim-speed", i), label, zoom_anim_speed == speed).on_click(
                        move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.double_tap_anim_speed = speed)
                            })
                        },
                    )
                }),
            ),
        );
        let preload_row = div()
            .w_full()
            .py(u(12.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(6.))
            .child(crate::slider::slider(
                "set-preload-size",
                "Page preload amount",
                preload_size as i32,
                4,
                20,
                false,
                crate::theme().primary,
                format!("{preload_size} pages"),
                self.slider_drag.clone(),
                {
                    let store = self.store.clone();
                    Rc::new(move |v, _, cx| {
                        let count = v.clamp(4, 20) as u8;
                        store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.preload_size = count));
                    })
                },
                None,
            ))
            .child(
                div()
                    .text_size(u(13.))
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child("How many upcoming pages stay decoded ahead of your reading position."),
            );
        let show_reading_mode_row = setting_row(
            "Show reading mode",
            "Briefly show the active reading mode when opening a chapter.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("show-mode", i), label, show_reading_mode == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.show_reading_mode = on)
                                })
                            },
                        )
                    }),
            ),
        );
        let detect_webtoons = prefs.detect_webtoons;
        let detect_webtoons_row = setting_row(
            "Detect webtoons",
            "Automatically switch webtoons and tall vertical strips to long-strip mode when a series uses the default reading mode.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("detect-webtoons", i), label, detect_webtoons == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.detect_webtoons = on)
                                })
                            },
                        )
                    }),
            ),
        );
        let (split_wide_vertical, split_wide_vertical_invert) =
            (prefs.split_wide_vertical, prefs.split_wide_vertical_invert);
        let webtoon_split_row = setting_row(
            "Split wide pages (long strip)",
            "Split landscape spreads into sequential halves in long-strip mode.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("wt-split-wide", i), label, split_wide_vertical == on)
                            .on_click(move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.split_wide_vertical = on)
                                })
                            })
                    }),
            ),
        );
        let webtoon_split_invert_row = setting_row(
            "Split order (long strip)",
            "Reverse which half of a split wide spread appears first in long-strip mode.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Normal"), (true, "Inverted")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (inv, label))| {
                        let store = self.store.clone();
                        small_button(
                            ("wt-split-inv", i),
                            label,
                            split_wide_vertical_invert == inv,
                        )
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.split_wide_vertical_invert = inv)
                            })
                        })
                    }),
            ),
        );
        let webtoon_dtap_zoom = prefs.webtoon_double_tap_zoom;
        let webtoon_dtap_row =
            setting_row(
                "Double-tap zoom (long strip)",
                "Double-click or double-tap to zoom in and out while reading in long-strip mode.",
                div().flex_none().flex().gap(u(6.)).children(
                    [(false, "Off"), (true, "On")].into_iter().enumerate().map(
                        |(i, (on, label))| {
                            let store = self.store.clone();
                            small_button(("wt-dtap-zoom", i), label, webtoon_dtap_zoom == on)
                                .on_click(move |_, _, cx| {
                                    store.update(cx, |s, cx| {
                                        s.edit_prefs(cx, |p| p.webtoon_double_tap_zoom = on)
                                    })
                                })
                        },
                    ),
                ),
            );
        let webtoon_disable_zoom_out = prefs.webtoon_disable_zoom_out;
        let webtoon_no_zoom_out_row = setting_row(
            "Disable zoom out (long strip)",
            "Keep long-strip pages at least 100% column width so zooming out never shrinks below fit width.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("wt-no-zoom-out", i), label, webtoon_disable_zoom_out == on)
                            .on_click(move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.webtoon_disable_zoom_out = on)
                                })
                            })
                    }),
            ),
        );
        let autoscroll_tenths = if prefs.autoscroll_interval_tenths == 0 {
            30
        } else {
            prefs.autoscroll_interval_tenths.clamp(5, 150)
        };
        let autoscroll_interval_row = div()
            .w_full()
            .py(u(12.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(6.))
            .child(crate::slider::slider(
                "set-autoscroll-interval",
                "Auto-scroll interval",
                autoscroll_tenths as i32,
                5,
                150,
                false,
                crate::theme().primary,
                format!("{:.1}s", autoscroll_tenths as f32 / 10.0),
                self.slider_drag.clone(),
                {
                    let store = self.store.clone();
                    Rc::new(move |v, _, cx| {
                        let tenths = v.clamp(5, 150) as u8;
                        store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.autoscroll_interval_tenths = tenths));
                    })
                },
                None,
            ))
            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                "Time between page turns or per viewport scroll pass when auto-scroll (A) is active.",
            ));
        let smooth_auto_scroll = prefs.smooth_auto_scroll;
        let smooth_autoscroll_row = setting_row(
            "Smooth auto-scroll",
            "Scroll continuously in long-strip mode instead of jumping once per interval.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("smooth-autoscroll", i), label, smooth_auto_scroll == on)
                            .on_click(move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.smooth_auto_scroll = on)
                                })
                            })
                    }),
            ),
        );
        let folder_per_manga_row = setting_row(
            "Save pages in series folders",
            "Create a subfolder per series inside the export folder when saving or exporting pages.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("folder-per-manga", i), label, folder_per_manga == on)
                            .on_click(move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.folder_per_manga = on)
                                })
                            })
                    }),
            ),
        );
        let export_custom = !prefs.export_dir.trim().is_empty();
        let active_export_dir = crate::store::resolve_export_dir(&prefs.export_dir)
            .display()
            .to_string();
        let export_dir_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(10.))
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Export folder"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(format!(
                        "Where Export page, Export spread, and Save cover save images. Currently: {active_export_dir}"
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.))
                    .child(div().flex_1().min_w_0().child(self.export_dir.clone()))
                    .child(small_button("export-folder-change", "Change", false).on_click(cx.listener(|this, _, _, cx| this.pick_export_dir(cx))))
                    .when(export_custom, |d| {
                        d.child(small_button("export-folder-reset", "Default", false).on_click(cx.listener(|this, _, _, cx| {
                            this.export_dir.update(cx, |i, cx| i.clear(cx));
                            this.store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.export_dir.clear()));
                        })))
                    }),
            );
        let (flash_on, flash_duration, flash_interval, flash_color) = (
            prefs.flash_on_page_change,
            prefs.flash_duration_ms,
            prefs.flash_interval,
            prefs.flash_color,
        );
        let flash_row = setting_row(
            "E-ink flash",
            "Briefly flash the screen on page turns to reduce ghosting on e-ink displays.",
            div().flex_none().flex().gap(u(6.)).children(
                [(false, "Off"), (true, "On")]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (on, label))| {
                        let store = self.store.clone();
                        small_button(("flash-toggle", i), label, flash_on == on).on_click(
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.flash_on_page_change = on)
                                })
                            },
                        )
                    }),
            ),
        );
        let flash_duration_row = setting_row(
            "Flash duration",
            "How long each e-ink flash stays visible.",
            div().flex_none().flex().flex_wrap().gap(u(6.)).children(
                [100u32, 250, 500, 750, 1000].into_iter().map(|ms| {
                    let store = self.store.clone();
                    small_button(
                        ("flash-dur", ms as usize),
                        format!("{ms}ms"),
                        flash_duration == ms,
                    )
                    .on_click(move |_, _, cx| {
                        store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.flash_duration_ms = ms))
                    })
                }),
            ),
        );
        let flash_interval_row = setting_row(
            "Flash interval",
            "Flash every N page turns.",
            div().flex_none().flex().flex_wrap().gap(u(6.)).children(
                [1u32, 2, 3, 5, 10].into_iter().map(|n| {
                    let store = self.store.clone();
                    let label = if n == 1 {
                        "Every 1".to_string()
                    } else {
                        format!("Every {n}")
                    };
                    small_button(("flash-int", n as usize), label, flash_interval == n).on_click(
                        move |_, _, cx| {
                            store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.flash_interval = n))
                        },
                    )
                }),
            ),
        );
        let flash_color_row = setting_row(
            "Flash color",
            "Solid flash color or alternating white then black pulse.",
            div().flex_none().flex().flex_wrap().gap(u(6.)).children(
                [
                    (crate::store::FlashColor::Black, "Black"),
                    (crate::store::FlashColor::White, "White"),
                    (crate::store::FlashColor::WhiteAndBlack, "White & Black"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (c, label))| {
                    let store = self.store.clone();
                    small_button(("flash-col", i), label, flash_color == c).on_click(
                        move |_, _, cx| {
                            store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.flash_color = c))
                        },
                    )
                }),
            ),
        );
        let side_padding = prefs.webtoon_side_padding;
        let padding_row = setting_row(
            "Webtoon side padding",
            "Side margins around pages in vertical long strip mode.",
            div().flex_none().flex().flex_wrap().gap(u(6.)).children(
                [
                    (0u8, "0%"),
                    (5, "5%"),
                    (10, "10%"),
                    (15, "15%"),
                    (20, "20%"),
                    (25, "25%"),
                ]
                .into_iter()
                .map(|(pct, label)| {
                    let store = self.store.clone();
                    small_button(("webtoon-pad", pct as usize), label, side_padding == pct)
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.webtoon_side_padding = pct)
                            })
                        })
                }),
            ),
        );

        let (skip_read, skip_filtered, skip_dupe) = {
            let p = self.store.read(cx).prefs();
            (p.skip_read, p.skip_filtered, p.skip_dupe)
        };
        let skip_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Skip chapters"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Turning between chapters steps past the chosen ones."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(small_button("skip-read", "Read", skip_read).on_click({
                        let store = self.store.clone();
                        move |_, _, cx| {
                            store.update(cx, |s, cx| {
                                s.edit_prefs(cx, |p| p.skip_read = !p.skip_read)
                            })
                        }
                    }))
                    .child(
                        small_button("skip-filtered", "Filtered", skip_filtered).on_click({
                            let store = self.store.clone();
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.skip_filtered = !p.skip_filtered)
                                })
                            }
                        }),
                    )
                    .child(
                        small_button("skip-dupe", "Duplicates", skip_dupe).on_click({
                            let store = self.store.clone();
                            move |_, _, cx| {
                                store.update(cx, |s, cx| {
                                    s.edit_prefs(cx, |p| p.skip_dupe = !p.skip_dupe)
                                })
                            }
                        }),
                    ),
            );

        let updates = {
            let s = self.store.read(cx);
            let off = s.prefs().updates_off;
            let (found, note) = (s.update.clone(), s.update_note);
            let have = crate::update::current()
                .map(|v| v.to_string())
                .unwrap_or_default();
            let chip = |id: &'static str, label: &'static str, value: bool| {
                let store = self.store.clone();
                small_button(id, label, off == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.updates_off = value))
                })
            };
            let ext_off = s.prefs().ext_updates_off;
            let ext_chip = |id: &'static str, label: &'static str, value: bool| {
                let store = self.store.clone();
                small_button(id, label, ext_off == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.ext_updates_off = value))
                })
            };
            let status = match &found {
                Some(u) => format!("Nano-Tail {} is available", u.version),
                None if note.is_empty() => format!("You have Nano-Tail {have}"),
                None => note.to_string(),
            };
            let store = self.store.clone();
            div()
                .w_full()
                .border_t_1()
                .border_b_1()
                .border_color(rgb(crate::theme().outline_variant))
                .flex()
                .flex_col()
                .child(
                    div()
                        .w_full()
                        .py(u(14.))
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .flex_1()
                                .min_w(u(120.))
                                .flex()
                                .flex_col()
                                .gap(u(4.))
                                .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Check for updates"))
                                .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Look for a new Nano-Tail release when the app starts, at most once a day. A banner links to the download. Nothing is installed for you.")),
                        )
                        .child(div().flex_none().flex().gap(u(6.)).child(chip("updates-off", "Off", true)).child(chip("updates-on", "On", false))),
                )
                .child(
                    div()
                        .w_full()
                        .py(u(14.))
                        .border_t_1()
                        .border_color(rgb(crate::theme().outline_variant))
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .flex_1()
                                .min_w(u(120.))
                                .flex()
                                .flex_col()
                                .gap(u(4.))
                                .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Check extension updates daily"))
                                .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Check your repos once a day in the background.")),
                        )
                        .child(div().flex_none().flex().gap(u(6.)).child(ext_chip("ext-check-off", "Off", true)).child(ext_chip("ext-check-on", "On", false))),
                )
                .child(
                    div()
                        .w_full()
                        .py(u(14.))
                        .border_t_1()
                        .border_color(rgb(crate::theme().outline_variant))
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(div().flex_1().min_w_0().font_family(fonts::mono()).text_size(u(13.)).child(status))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .gap(u(8.))
                                .children(found.map(|u| small_button("update-download", "Download", true).on_click(move |_, _, cx| cx.open_url(&u.url))))
                                .child(small_button("update-check", "Check now", false).on_click(move |_, _, cx| crate::update::check(store.clone(), true, cx)))
                                .child(small_button("library-refresh", "Refresh library", false).on_click(|_, _, cx| crate::library::refresh(cx))),
                        ),
                )
        };

        let font_rows = fonts::SLOTS.into_iter().enumerate().map(|(slot, (key, label, default))| {
            let current = self.store.read(cx).prefs().fonts.get(key).cloned();
            let open = self.font_open == Some(slot);
            let list = open.then(|| {
                let lead = usize::from(self.font_search.read(cx).text.trim().is_empty());
                let rows = uniform_list(
                    ("font-list", slot),
                    self.font_matches.len() + lead,
                    cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                        let current = this.store.read(cx).prefs().fonts.get(key).cloned();
                        range
                            .map(|ix| {
                                let row = div().id(("font", ix)).w_full().h(u(34.)).px(u(12.)).rounded(u(6.)).flex().items_center().gap_3();
                                let pick = |row: gpui::Stateful<gpui::Div>, on: bool| {
                                    row.cursor_pointer()
                                        .when(on, |d| d.bg(rgb(crate::theme().surface_container_highest)).font_weight(FontWeight::SEMIBOLD))
                                        .when(!on, |d| d.text_color(rgb(crate::theme().on_surface_variant)).hover(|s| s.bg(rgb(crate::theme().surface_container_highest)).text_color(rgb(crate::theme().on_surface))))
                                };
                                if ix < lead {
                                    return pick(row, current.is_none())
                                        .child(format!("{default} (default)"))
                                        .on_click(cx.listener(move |this, _, _, cx| this.choose_font(slot, None, cx)))
                                        .into_any_element();
                                }
                                let name = this.font_matches[ix - lead];
                                let row = row.child(div().flex_1().min_w_0().truncate().child(name));
                                if fonts::installed(&this.font_files, name) {
                                    pick(row, current.as_deref() == Some(name))
                                        .on_click(cx.listener(move |this, _, _, cx| this.choose_font(slot, Some(name), cx)))
                                        .into_any_element()
                                } else if this.downloading.contains(&name) {
                                    row.text_color(rgb(crate::theme().on_surface_faint)).child(div().text_size(u(12.)).child("Downloading…")).into_any_element()
                                } else {
                                    row.text_color(rgb(crate::theme().on_surface_faint))
                                        .child(
                                            div()
                                                .id(("font-download", ix))
                                                .flex_none()
                                                .size(u(26.))
                                                .rounded(u(13.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                                                .child(gpui::svg().path("icons/download.svg").size(u(16.)).text_color(rgb(crate::theme().on_surface_variant)))
                                                .on_click(cx.listener(move |this, _, _, cx| this.download_font(name, cx))),
                                        )
                                        .into_any_element()
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.font_scroll)
                .size_full();
                div()
                    .flex()
                    .flex_col()
                    .gap(u(8.))
                    .child(self.font_search.clone())
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(u(280.))
                            .p(u(6.))
                            .rounded(u(10.))
                            .border_1()
                            .border_color(rgb(crate::theme().outline))
                            .child(rows)
                            .child(crate::scrollbar::vertical(
                                "settings-fonts",
                                crate::scrollbar::ScrollTarget::Uniform(self.font_scroll.clone()),
                                gpui::px(0.),
                            )),
                    )
            });
            let note = open.then(|| self.font_failed.clone()).flatten().map(|(name, why)| {
                let page = format!("https://fonts.google.com/specimen/{}", name.replace(' ', "+"));
                div()
                    .flex()
                    .flex_col()
                    .gap(u(8.))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(format!(
                        "Couldn’t download {name} ({why}). Download it yourself from Google Fonts and put its .ttf files in {}, then open this list again.",
                        fonts::folder()
                    )))
                    .child(
                        div()
                            .flex()
                            .gap(u(6.))
                            .child(small_button(("font-page", slot), "Open Google Fonts", true).on_click(cx.listener(move |_, _, _, cx| cx.open_url(&page))))
                            .child(small_button(("font-folder", slot), "Open fonts folder", false).on_click(cx.listener(|_, _, _, cx| {
                                let _ = std::fs::create_dir_all(fonts::dir());
                                cx.reveal_path(&fonts::dir());
                            }))),
                    )
            });
            div()
                .w_full()
                .py(u(14.))
                .border_b_1()
                .border_color(rgb(crate::theme().outline_variant))
                .flex()
                .flex_col()
                .gap(u(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(div().flex_1().min_w_0().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child(label))
                        .child(small_button(("font-slot", slot), "", open).child(current.clone().unwrap_or_else(|| default.to_string())).on_click(cx.listener(move |this, _, _, cx| {
                            this.font_open = if this.font_open == Some(slot) { None } else { Some(slot) };
                            if this.font_open.is_some() {
                                this.font_scroll = Default::default();
                                this.font_search.update(cx, |i, cx| i.clear(cx));
                                this.scan_fonts(cx);
                            }
                            cx.notify();
                        }))),
                )
                .children(note)
                .children(list)
        });
        let fonts_note = div().pt(u(10.)).text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Search all of Google Fonts, then click a font’s download icon before using it. It saves to the Nano-Tail fonts folder.");

        let chosen = self.store.read(cx).prefs().host_heap_mb;
        let auto = crate::host::auto_heap_mb();
        let effective = chosen.unwrap_or(auto);
        let restart = crate::host::LAUNCH_HEAP_MB
            .get()
            .is_some_and(|m| *m != effective);
        let store = self.store.clone();
        let heap_choice = move |id: (&'static str, usize), label: String, value: Option<u32>| {
            let store = store.clone();
            small_button(id, "", chosen == value)
                .child(label)
                .on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.host_heap_mb = value))
                })
        };
        let heap_chips: Vec<_> =
            std::iter::once(heap_choice(("heap", 0), format!("Auto · {auto} MB"), None))
                .chain(
                    crate::host::HEAP_CHOICES_MB
                        .map(|mb| heap_choice(("heap", mb as usize), format!("{mb} MB"), Some(mb))),
                )
                .collect();
        let heap = div()
            .w_full()
            .py(u(14.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Extension memory"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("How much memory extensions can use."),
                    )
                    .when(restart, |d| {
                        d.child(
                            div()
                                .text_size(u(13.))
                                .text_color(rgb(crate::theme().primary_text))
                                .child("Restart Nano-Tail to apply"),
                        )
                    }),
            )
            .child(div().flex_none().flex().gap(u(6.)).children(heap_chips));

        let sync_opts = self.store.read(cx).sync_config().options;
        let (sync_label, sync_dot) = match &self.store.read(cx).sync_status {
            SyncStatus::Idle => (
                if self.store.read(cx).sync_config().key.is_empty() {
                    "Not set up".to_string()
                } else if !sync_opts.can_sync() {
                    "Nothing selected to sync".into()
                } else {
                    "Not synced yet".into()
                },
                crate::theme().on_surface_faint,
            ),
            SyncStatus::Syncing(stage) => ((*stage).into(), BUSY),
            SyncStatus::Done(at) => (
                format!("Synced {}", crate::store::ago(*at, crate::store::now_ms())),
                OK,
            ),
            SyncStatus::Failed(e) => (e.clone(), crate::theme().primary),
        };
        let sync_toggle = |id: &'static str,
                           title: &'static str,
                           note: &'static str,
                           on: bool,
                           locked: bool,
                           nested: bool,
                           flip: fn(&mut crate::sync::SyncOptions),
                           store: Entity<Store>| {
            let row = checkbox(id, title, note, on, locked, nested);
            if locked {
                row
            } else {
                row.on_click(move |_, _, cx| store.update(cx, |s, cx| s.set_sync_options(flip, cx)))
            }
        };
        let sync_parts: [(
            &'static str,
            &'static str,
            &'static str,
            bool,
            fn(&mut crate::sync::SyncOptions),
        ); 3] = [
            (
                "sync-opt-chapters",
                "Chapters",
                "Read marks, bookmarks and page progress",
                sync_opts.sync_chapters(),
                |o| o.chapters = !o.chapters,
            ),
            (
                "sync-opt-tracking",
                "Tracking",
                "Linked tracker entries",
                sync_opts.sync_tracking(),
                |o| o.tracking = !o.tracking,
            ),
            (
                "sync-opt-history",
                "History",
                "Last read timestamps and Continue reading",
                sync_opts.sync_history(),
                |o| o.history = !o.history,
            ),
        ];
        let sync_btn = icon_action("sync-now", "icons/refresh.svg", "Sync now", true);
        let sync_btn = if sync_opts.can_sync() {
            sync_btn.on_click(cx.listener(|this, _, _, cx| this.sync_now(cx)))
        } else {
            sync_btn.opacity(0.45).cursor_default()
        };
        let hidden = self.sync_key.read(cx).secret;
        let eye = div()
            .id("sync-key-eye")
            .flex_none()
            .size(u(34.))
            .rounded(u(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
            .child(
                gpui::svg()
                    .path(if hidden {
                        "icons/eye.svg"
                    } else {
                        "icons/eye-off.svg"
                    })
                    .size(u(16.))
                    .text_color(rgb(crate::theme().on_surface_variant)),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.sync_key.update(cx, |i, cx| {
                    i.secret = !i.secret;
                    cx.notify();
                })
            }));
        let named = |name: &'static str| {
            div().flex_1().min_w_0().flex().flex_col().gap(u(6.)).child(
                div()
                    .text_size(u(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(crate::theme().on_surface_variant))
                    .child(name),
            )
        };
        let sync_on_focus = self.store.read(cx).prefs().sync_on_focus;
        let sync_focus_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, sync_on_focus == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.sync_on_focus = value))
                })
            };
        let sync_focus_row = div()
            .mt(u(4.))
            .pt(u(12.))
            .border_t_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Sync when returning to window"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Start a sync when switching back to Nano-Tail from another window."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(sync_focus_chip("sync-on-focus-off", "Off", false, self.store.clone()))
                    .child(sync_focus_chip("sync-on-focus-on", "On", true, self.store.clone())),
            );
        let sync = div()
            .w_full()
            .py(u(14.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_col()
            .gap(u(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(12.))
                    .child(icon_tile("icons/refresh.svg", 18.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("SyncYomi"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "Syncs library and progress. Use the same server and API key as on your phone.",
                            )),
                    )
                    .child(status_pill(sync_label, sync_dot)),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(u(12.))
                    .child(named("Server URL").child(self.sync_host.clone()))
                    .child(named("API key").child(div().flex().items_center().gap(u(6.)).child(div().flex_1().min_w_0().child(self.sync_key.clone())).child(eye)))
                    .child(sync_btn),
            )
            .child(
                div()
                    .mt(u(4.))
                    .pt(u(12.))
                    .border_t_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .flex_col()
                    .child(div().text_size(u(14.)).font_weight(FontWeight::SEMIBOLD).child("What to sync"))
                    .child(
                        div()
                            .pt(u(2.))
                            .pb(u(6.))
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Unchecked items are excluded from both uploads and remote updates."),
                    )
                    .child(sync_toggle("sync-opt-library", "Library entries", "Series in your library", sync_opts.library_entries, false, false, |o| o.library_entries = !o.library_entries, self.store.clone()))
                    .child(
                        div()
                            .ml(u(9.))
                            .mb(u(4.))
                            .pl(u(20.))
                            .border_l_1()
                            .border_color(rgb(crate::theme().outline_variant))
                            .flex()
                            .flex_col()
                            .children(sync_parts.map(|(id, title, note, on, flip)| sync_toggle(id, title, note, on, !sync_opts.library_entries, true, flip, self.store.clone()))),
                    )
                    .child(sync_toggle("sync-opt-categories", "Categories", "Category list and series assignments", sync_opts.categories, false, false, |o| o.categories = !o.categories, self.store.clone())),
            )
            .child(sync_focus_row);

        let backup = div()
            .w_full()
            .py(u(14.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap(u(12.))
            .child(icon_tile("icons/archive.svg", 18.))
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Backup"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                        "Library, categories, progress and tracking as a Mihon .tachibk file.",
                    ))
                    .when(!self.backup_note.is_empty(), |d| d.child(div().text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(self.backup_note.clone()))),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(icon_action("backup-export", "icons/upload.svg", "Export", false).on_click(cx.listener(|this, _, _, cx| this.export_backup(cx))))
                    .child(icon_action("backup-import", "icons/download.svg", "Import", false).on_click(cx.listener(|this, _, _, cx| this.import_backup(cx)))),
            );

        let trackers = crate::track::TRACKERS
            .into_iter()
            .filter(|t| crate::track::configured(*t))
            .map(|tracker| {
                let user = self.store.read(cx).login(tracker).map(|l| l.user.clone());
                let waiting = self.signing_in == Some(tracker);
                let (note, dot) = match &user {
                    Some(name) => (format!("Signed in as {name}"), OK),
                    None if waiting && crate::track::uses_password(tracker) => {
                        ("Signing in…".into(), BUSY)
                    }
                    None if waiting => ("Waiting for the browser…".into(), BUSY),
                    None => ("Not signed in".to_string(), crate::theme().on_surface_faint),
                };
                let (plain, colour) = crate::track::icons(tracker);
                let logo = match &user {
                    Some(_) => img(colour)
                        .flex_none()
                        .size(u(34.))
                        .rounded(u(8.))
                        .into_any_element(),
                    None if plain.ends_with(".svg") => icon_tile(plain, 24.).into_any_element(),
                    None => img(plain)
                        .flex_none()
                        .size(u(34.))
                        .rounded(u(8.))
                        .into_any_element(),
                };
                let button = match user {
                    Some(_) => small_button(("tracker-out", tracker as usize), "Sign out", false)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let old = this.store.read(cx).login(tracker).cloned();
                            this.store
                                .update(cx, |s, cx| s.set_login(tracker, None, cx));
                            if let Some(login) = old {
                                std::thread::spawn(move || crate::track::revoke(tracker, &login));
                            }
                        })),
                    None => small_button(("tracker-in", tracker as usize), "Sign in", true)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if crate::track::uses_password(tracker) {
                                this.login_open = Some(tracker);
                                this.track_note.clear();
                                // Kitsu only signs in by email.
                                let hint = if tracker == crate::track::KITSU {
                                    "Email"
                                } else {
                                    "Username"
                                };
                                this.login_user.update(cx, |i, cx| {
                                    i.placeholder = hint.into();
                                    i.focus(window, cx)
                                });
                                cx.notify();
                            } else {
                                this.sign_in(tracker, cx)
                            }
                        })),
                };
                let form = (self.login_open == Some(tracker) && user.is_none()).then(|| {
                    div()
                        .pb(u(12.))
                        .flex()
                        .items_center()
                        .gap(u(10.))
                        .child(div().flex_1().min_w_0().child(self.login_user.clone()))
                        .child(div().flex_1().min_w_0().child(self.login_pass.clone()))
                        .child(
                            small_button("tracker-submit", "Sign in", true)
                                .on_click(cx.listener(|this, _, _, cx| this.password_sign_in(cx))),
                        )
                        .child(small_button("tracker-cancel", "Cancel", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.login_open = None;
                                cx.notify();
                            }),
                        ))
                });
                div()
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .child(
                        div()
                            .py(u(12.))
                            .flex()
                            .items_center()
                            .gap(u(12.))
                            .child(logo)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(u(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(crate::track::name(tracker)),
                            )
                            .child(status_pill(note, dot))
                            .child(button),
                    )
                    .children(form)
            });
        let auto_track = self.store.read(cx).prefs().auto_update_track;
        let auto_track_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, auto_track == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.auto_update_track = value)
                    })
                })
            };
        let auto_track_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Update on read"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child(
                                "Push each linked tracker's progress when you finish a chapter.",
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(auto_track_chip(
                        "track-auto-off",
                        "Off",
                        false,
                        self.store.clone(),
                    ))
                    .child(auto_track_chip(
                        "track-auto-on",
                        "On",
                        true,
                        self.store.clone(),
                    )),
            );
        let mark_track = self.store.read(cx).prefs().auto_update_track_on_mark_read;
        let mark_track_chip = |id: &'static str,
                               label: &'static str,
                               value: crate::store::AutoTrackOnMarkRead,
                               store: Entity<Store>| {
            small_button(id, label, mark_track == value).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| {
                    s.edit_prefs(cx, |p| p.auto_update_track_on_mark_read = value)
                })
            })
        };
        let mark_track_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(
                        div()
                            .text_size(u(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Update on mark read"),
                    )
                    .child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child("Update linked trackers when you manually mark chapters read."),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(mark_track_chip(
                        "track-mark-never",
                        "Never",
                        crate::store::AutoTrackOnMarkRead::Never,
                        self.store.clone(),
                    ))
                    .child(mark_track_chip(
                        "track-mark-ask",
                        "Ask",
                        crate::store::AutoTrackOnMarkRead::Ask,
                        self.store.clone(),
                    ))
                    .child(mark_track_chip(
                        "track-mark-always",
                        "Always",
                        crate::store::AutoTrackOnMarkRead::Always,
                        self.store.clone(),
                    )),
            );
        let smart_track = !self.store.read(cx).prefs().no_smart_track_sync;
        let smart_track_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, smart_track == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.no_smart_track_sync = !value)
                    })
                })
            };
        let smart_track_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Smart tracker sync"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("Fetch latest progress, status, and score from each tracker before pushing updates so newer changes from other devices aren't overwritten.")),
            )
            .child(div().flex_none().flex().gap(u(6.)).child(smart_track_chip("track-smart-off", "Off", false, self.store.clone())).child(smart_track_chip("track-smart-on", "On", true, self.store.clone())));
        let track_add = self.store.read(cx).prefs().track_on_add;
        let track_add_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, track_add == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.track_on_add = value))
                })
            };
        let track_add_row = div()
            .w_full()
            .py(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Track on add"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child("When adding a series to your library, link signed-in trackers that match its title.")),
            )
            .child(div().flex_none().flex().gap(u(6.)).child(track_add_chip("track-add-off", "Off", false, self.store.clone())).child(track_add_chip("track-add-on", "On", true, self.store.clone())));
        let tracking = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(crate::theme().outline_variant))
            .child(auto_track_row)
            .child(mark_track_row)
            .child(smart_track_row)
            .child(track_add_row)
            .children(trackers)
            .when(!self.track_note.is_empty(), |d| d.child(div().pt(u(10.)).text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(self.track_note.clone())))
            .child(div().pt(u(10.)).text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                "Link a series from its page under Tracking. Chapters you read in Nano-Tail then count on your list there.",
            ));

        let query = self.search.read(cx).text.trim().to_string();
        let searching = !query.is_empty();
        let active_tab = self.tab;
        let show = |tab: SettingsTab, title: &str, keywords: &str| -> bool {
            if searching {
                section_matches(&query, title, keywords)
            } else {
                active_tab == tab
            }
        };
        let show_appearance = show(
            SettingsTab::Appearance,
            "Appearance",
            "theme mode light dark system pure black custom hex color wheel density touch 7 inch handheld classic scale zoom ui scale color scheme sidebar icons kanji tabs labels cover backdrop hero series header blur close to tray system tray minimize background keep running",
        );
        let show_fonts = show(
            SettingsTab::Appearance,
            "Fonts",
            "font family sans serif mono cjk typeface",
        );
        let show_categories = show(
            SettingsTab::Library,
            "Categories",
            "category tabs organize library picker dial tabs shelves categorized display sort",
        );
        let show_nsfw = show(
            SettingsTab::Library,
            "NSFW",
            "nsfw adult mature hide filter content warning safe mixed 18+",
        );
        let show_tracking = show(
            SettingsTab::Services,
            "Tracking",
            "tracker anilist mal mangabaka mangaupdates shiksha login update read mark read ask always never smart sync refresh add",
        );
        let show_sync = show(
            SettingsTab::Services,
            "Sync",
            "sync syncyomi server host key device exclude exclusion include options library categories chapters tracking history focus window return tab activate",
        );
        let show_backup = show(
            SettingsTab::Services,
            "Backup",
            "backup restore export import mihon tachiyomi",
        );
        let incognito = self.store.read(cx).prefs().incognito;
        let incognito_chip =
            |id: &'static str, label: &'static str, value: bool, store: Entity<Store>| {
                small_button(id, label, incognito == value).on_click(move |_, _, cx| {
                    store.update(cx, |s, cx| s.edit_prefs(cx, |p| p.incognito = value))
                })
            };
        let privacy_row = div()
            .w_full()
            .py(u(14.))
            .border_t_1()
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .items_center()
            .gap_4()
            .child(
                div()
                    .flex_1()
                    .min_w(u(120.))
                    .flex()
                    .flex_col()
                    .gap(u(4.))
                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Incognito mode"))
                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                        "Pause reading history, chapter marks, and automatic tracker updates across all sources.",
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap(u(6.))
                    .child(incognito_chip("incognito-off", "Off", false, self.store.clone()))
                    .child(incognito_chip("incognito-on", "On", true, self.store.clone())),
            );
        let (solver_enabled, solver_timeout, doh_provider, verbose_logging) = {
            let p = self.store.read(cx).prefs();
            (
                p.solver_enabled,
                p.solver_timeout_secs,
                p.doh_provider,
                p.verbose_logging,
            )
        };
        let solver_toggle_chip = |id: &'static str, label: &'static str, value: bool| {
            small_button(id, label, solver_enabled == value).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.store
                        .update(cx, |s, cx| s.edit_prefs(cx, |p| p.solver_enabled = value));
                    crate::solver::set_enabled(value);
                    cx.notify();
                },
            ))
        };
        let timeout_choices: [u32; 4] = [30, 60, 90, 120];
        let solver_timeout_chips: Vec<_> = timeout_choices
            .into_iter()
            .map(|secs| {
                small_button(
                    ("solver-timeout", secs as usize),
                    format!("{secs}s"),
                    solver_timeout == secs,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.solver_timeout_secs = secs)
                    });
                    crate::solver::set_timeout_secs(secs);
                    cx.notify();
                }))
            })
            .collect();
        let cloudflare = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(crate::theme().outline_variant))
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Use solver"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "Try FlareSolverr or Byparr before falling back to the built-in challenge window.",
                            )),
                    )
                    .child(div().flex_none().flex().gap(u(6.)).child(solver_toggle_chip("solver-off", "Off", false)).child(solver_toggle_chip("solver-on", "On", true))),
            )
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .flex_col()
                    .gap(u(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(u(120.))
                                    .flex()
                                    .flex_col()
                                    .gap(u(4.))
                                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Solver URL"))
                                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                        "Optional FlareSolverr or Byparr address, tried first.",
                                    )),
                            )
                            .child(div().flex_none().w(u(320.)).child(self.solver.clone()))
                            .child(small_button("solver-test", if self.solver_testing { "Testing…" } else { "Test" }, false).on_click(cx.listener(|this, _, _, cx| this.test_solver(cx)))),
                    )
                    .when(!self.solver_status.is_empty(), |d| {
                        d.child(div().text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(self.solver_status.clone()))
                    }),
            )
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Solver timeout"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "How long FlareSolverr or Byparr waits for a challenge to solve.",
                            )),
                    )
                    .child(div().flex_none().flex().gap(u(6.)).children(solver_timeout_chips)),
            );

        let torrserver_enabled = self.store.read(cx).prefs().torrserver_enabled;
        let ts_toggle_chip = |id: &'static str, label: &'static str, value: bool| {
            small_button(id, label, torrserver_enabled == value).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.store.update(cx, |s, cx| {
                        s.edit_prefs(cx, |p| p.torrserver_enabled = value)
                    });
                    crate::torrserver::set_enabled(value);
                    if !value {
                        this.refresh_torrserver_status(cx);
                    }
                    cx.notify();
                },
            ))
        };
        let ts_run_label = if self.torrserver_busy {
            "Working…"
        } else if self.torrserver_running && self.torrserver_managed {
            "Stop"
        } else {
            "Start"
        };
        let ts_dl_label = if self.torrserver_installed {
            "Update"
        } else {
            "Download"
        };
        let torrserver = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(crate::theme().outline_variant))
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Built-in TorrServer"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "Start TorrServer on demand when an extension requests torrent streaming.",
                            )),
                    )
                    .child(div().flex_none().flex().gap(u(6.)).child(ts_toggle_chip("ts-off", "Off", false)).child(ts_toggle_chip("ts-on", "On", true))),
            )
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .flex_col()
                    .gap(u(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(u(120.))
                                    .flex()
                                    .flex_col()
                                    .gap(u(4.))
                                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Port"))
                                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                        "Loopback HTTP port used by the managed TorrServer process.",
                                    )),
                            )
                            .child(div().flex_none().w(u(100.)).child(self.torrserver_port.clone()))
                            .child(small_button("ts-run", ts_run_label, false).on_click(cx.listener(|this, _, _, cx| this.toggle_torrserver_process(cx))))
                            .child(small_button("ts-dl", ts_dl_label, false).on_click(cx.listener(|this, _, _, cx| this.download_torrserver(cx))))
                            .child(small_button("ts-refresh", "Check", false).on_click(cx.listener(|this, _, _, cx| this.refresh_torrserver_status(cx)))),
                    )
                    .when(!self.torrserver_status.is_empty(), |d| {
                        d.child(div().text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(self.torrserver_status.clone()))
                    }),
            );

        let doh_choices: [(&'static str, &'static str, DohProvider); 6] = [
            ("doh-off", "Off", DohProvider::Off),
            ("doh-cf", "Cloudflare", DohProvider::Cloudflare),
            ("doh-google", "Google", DohProvider::Google),
            ("doh-quad9", "Quad9", DohProvider::Quad9),
            ("doh-adguard", "AdGuard", DohProvider::AdGuard),
            ("doh-custom", "Custom", DohProvider::Custom),
        ];
        let doh_chips: Vec<_> = doh_choices
            .into_iter()
            .map(|(id, label, provider)| {
                small_button(id, label, doh_provider == provider).on_click(
                    cx.listener(move |this, _, _, cx| this.set_doh_provider(provider, cx)),
                )
            })
            .collect();
        let network = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(crate::theme().outline_variant))
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .flex_col()
                    .gap(u(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(u(120.))
                                    .flex()
                                    .flex_col()
                                    .gap(u(4.))
                                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Default User-Agent"))
                                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                        "Overrides the default HTTP User-Agent string used by extensions when none is specified.",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(8.))
                            .child(div().flex_1().min_w_0().child(self.user_agent.clone()))
                            .child(small_button("ua-apply", "Apply", true).on_click(cx.listener(|this, _, _, cx| this.apply_network_config(cx))))
                            .child(small_button("ua-reset", "Reset", false).on_click(cx.listener(|this, _, _, cx| this.reset_user_agent(cx)))),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .flex_col()
                    .gap(u(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(u(120.))
                                    .flex()
                                    .flex_col()
                                    .gap(u(4.))
                                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("DNS-over-HTTPS"))
                                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                        "Resolve extension traffic over HTTPS instead of the system DNS resolver.",
                                    )),
                            )
                            .child(div().flex_none().flex().flex_wrap().gap(u(6.)).children(doh_chips)),
                    )
                    .when(doh_provider == DohProvider::Custom, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(u(8.))
                                .child(div().flex_1().min_w_0().child(self.doh_url.clone()))
                                .child(div().w(u(280.)).child(self.doh_bootstrap.clone()))
                                .child(small_button("doh-apply", "Apply", true).on_click(cx.listener(|this, _, _, cx| this.apply_network_config(cx)))),
                        )
                    })
                    .when(!self.network_note.is_empty(), |d| {
                        d.child(div().text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(self.network_note.clone()))
                    }),
            )
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Cookies and webview data"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "Remove saved extension cookies, per-site User-Agent overrides, and webview browsing data.",
                            )),
                    )
                    .child(small_button("cookies-clear-all", if self.cookies_cleared { "Cleared" } else { "Clear all" }, false).on_click(cx.listener(|this, _, _, cx| this.clear_all_cookies(cx)))),
            );

        let maintenance = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(crate::theme().outline_variant))
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Refresh library covers"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "Clear the cover cache and fetch fresh cover URLs for saved library series.",
                            )),
                    )
                    .child(small_button("maint-refresh-covers", "Refresh covers", false).on_click(cx.listener(|this, _, _, cx| {
                        let count = crate::library::refresh_covers(cx);
                        this.covers_cleared = true;
                        this.maintenance_note = if count == 0 {
                            "No installed library series to refresh".into()
                        } else {
                            format!("Refreshing covers for {count} library series…")
                        };
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Update library titles"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "Sync titles and metadata for every library series from its installed source.",
                            )),
                    )
                    .child(small_button("maint-update-titles", "Update titles", false).on_click(cx.listener(|this, _, _, cx| {
                        let count = crate::library::update_library_titles(cx);
                        this.maintenance_note = if count == 0 {
                            "No installed library series to update".into()
                        } else {
                            format!("Updating titles for {count} library series…")
                        };
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Reset viewer flags"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "Clear per-series reading mode overrides so all series follow the global reader setting.",
                            )),
                    )
                    .child(small_button("maint-reset-viewer", "Reset flags", false).on_click(cx.listener(|this, _, _, cx| {
                        let count = this.store.update(cx, |s, cx| s.reset_viewer_flags(cx));
                        this.maintenance_note = if count == 0 {
                            "All series already use the default reading mode".into()
                        } else {
                            format!("Reset reading mode override on {count} series")
                        };
                        cx.notify();
                    }))),
            )
            .when(!self.maintenance_note.is_empty(), |d| {
                d.child(div().pt(u(8.)).text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(self.maintenance_note.clone()))
            });

        let verbose_chip = |id: &'static str, label: &'static str, value: bool| {
            small_button(id, label, verbose_logging == value).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.store
                        .update(cx, |s, cx| s.edit_prefs(cx, |p| p.verbose_logging = value));
                    crate::logs::set_verbose(value);
                    let prefs = this.store.read(cx).prefs().clone();
                    crate::apply_host_network_config(this.host.clone(), prefs, cx);
                    cx.notify();
                },
            ))
        };
        let log_entries = if self.logs_open {
            crate::logs::snapshot()
        } else {
            Vec::new()
        };
        let log_lines: Vec<_> = log_entries
            .into_iter()
            .rev()
            .map(|entry| {
                div()
                    .text_size(u(12.))
                    .font_family(crate::fonts::mono())
                    .text_color(rgb(match entry.level {
                        crate::logs::LogLevel::Error => crate::theme().primary_text,
                        crate::logs::LogLevel::Warn => crate::theme().on_surface,
                        crate::logs::LogLevel::Info | crate::logs::LogLevel::Debug => {
                            crate::theme().on_surface_variant
                        }
                    }))
                    .child(format!(
                        "[{}] [{}] [{}] {}",
                        crate::logs::format_time(entry.ts_ms),
                        entry.level.tag(),
                        entry.source,
                        entry.message
                    ))
            })
            .collect();
        let troubleshooting = div()
            .w_full()
            .border_t_1()
            .border_color(rgb(crate::theme().outline_variant))
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w(u(120.))
                            .flex()
                            .flex_col()
                            .gap(u(4.))
                            .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Verbose logging"))
                            .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                "Include host debug lines and HTTP request timings in the log buffer (sensitive headers are redacted).",
                            )),
                    )
                    .child(div().flex_none().flex().gap(u(6.)).child(verbose_chip("logs-verbose-off", "Off", false)).child(verbose_chip("logs-verbose-on", "On", true))),
            )
            .child(
                div()
                    .w_full()
                    .py(u(14.))
                    .border_b_1()
                    .border_color(rgb(crate::theme().outline_variant))
                    .flex()
                    .flex_col()
                    .gap(u(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(u(120.))
                                    .flex()
                                    .flex_col()
                                    .gap(u(4.))
                                    .child(div().text_size(u(15.)).font_weight(FontWeight::SEMIBOLD).child("Log viewer"))
                                    .child(div().text_size(u(13.)).text_color(rgb(crate::theme().on_surface_variant)).child(
                                        "Inspect recent extension and network logs or export a redacted log file.",
                                    )),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .gap(u(6.))
                                    .child(small_button("logs-toggle", if self.logs_open { "Hide logs" } else { "Show logs" }, self.logs_open).on_click(cx.listener(|this, _, _, cx| {
                                        this.logs_open = !this.logs_open;
                                        cx.notify();
                                    })))
                                    .child(small_button("logs-export", "Export", false).on_click(cx.listener(|this, _, _, cx| this.export_logs(cx))))
                                    .child(small_button("logs-clear", "Clear", false).on_click(cx.listener(|this, _, _, cx| {
                                        crate::logs::clear();
                                        this.log_note = "Cleared buffered logs".into();
                                        cx.notify();
                                    }))),
                            ),
                    )
                    .when(!self.log_note.is_empty(), |d| {
                        d.child(div().text_size(u(13.)).text_color(rgb(crate::theme().primary_text)).child(self.log_note.clone()))
                    })
                    .when(self.logs_open, |d| {
                        d.child(
                            div()
                                .id("settings-log-viewer")
                                .w_full()
                                .h(u(260.))
                                .p(u(10.))
                                .rounded(u(8.))
                                .border_1()
                                .border_color(rgb(crate::theme().outline_variant))
                                .bg(rgb(crate::theme().surface_container_high))
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(u(4.))
                                .when(log_lines.is_empty(), |d| {
                                    d.child(div().text_size(u(12.)).font_family(crate::fonts::mono()).text_color(rgb(crate::theme().on_surface_faint)).child("No log entries yet."))
                                })
                                .children(log_lines),
                        )
                    }),
            );

        let show_privacy = show(
            SettingsTab::Advanced,
            "Privacy",
            "privacy incognito history tracking private",
        );
        let show_updates = crate::update::current().is_some()
            && show(
                SettingsTab::Advanced,
                "Updates",
                "update version release check",
            );
        let show_cloudflare = show(
            SettingsTab::Advanced,
            "Cloudflare",
            "cloudflare solver flaresolverr byparr timeout test enable",
        );
        let show_torrserver = show(
            SettingsTab::Advanced,
            "Torrent server",
            "torrent torrserver nyaa stream port",
        );
        let show_network = show(
            SettingsTab::Advanced,
            "Network",
            "network user agent ua doh dns https cloudflare google quad9 adguard cookies webview",
        );
        let show_maintenance = show(
            SettingsTab::Advanced,
            "Maintenance",
            "maintenance refresh covers update titles reset viewer flags reading mode library",
        );
        let show_troubleshooting = show(
            SettingsTab::Advanced,
            "Troubleshooting",
            "troubleshooting logs log viewer verbose crash dump export debug",
        );
        let show_storage = show(
            SettingsTab::Advanced,
            "Storage",
            "storage cache covers pages clear",
        );
        let show_memory = show(SettingsTab::Advanced, "Memory", "memory heap ram host jvm");
        let filter_rows =
            |sec: &str, rows: Vec<(&'static str, gpui::AnyElement)>| -> Vec<gpui::AnyElement> {
                rows.into_iter()
                    .filter(|(kw, _)| !searching || row_matches(&query, sec, kw))
                    .map(|(_, el)| el)
                    .collect()
            };

        let mut reading_rows: Vec<(&'static str, gpui::AnyElement)> = vec![(
            "reading mode ltr rtl vertical paged switcher shortcut",
            reading.into_any_element(),
        )];
        if paged_mode {
            reading_rows.push((
                "page layout single double automatic spread paged",
                page_layout.into_any_element(),
            ));
            if page_layout_pref != crate::store::PageLayout::Single || searching {
                reading_rows.push((
                    "invert double pages swap spread left right",
                    invert_double_row.into_any_element(),
                ));
            }
        }
        reading_rows.push(("page spacing gap margins", page_spacing.into_any_element()));
        reading_rows.push((
            "image scale fit width height original screen paged",
            image_scale_row.into_any_element(),
        ));
        if paged_mode {
            reading_rows.push((
                "zoom start position automatic left right center",
                zoom_start_row.into_any_element(),
            ));
            reading_rows.push((
                "navigate to pan zoomed turn arrow tap",
                nav_to_pan_row.into_any_element(),
            ));
        }
        reading_rows.push((
            "double tap zoom animation speed normal fast none",
            zoom_speed_row.into_any_element(),
        ));
        reading_rows.push((
            "page preload amount cache ahead pages",
            preload_row.into_any_element(),
        ));
        reading_rows.push((
            "show reading mode toast open chapter",
            show_reading_mode_row.into_any_element(),
        ));
        reading_rows.push((
            "detect webtoons auto long strip manhwa manhua",
            detect_webtoons_row.into_any_element(),
        ));
        if !paged_mode || searching {
            reading_rows.push((
                "webtoon side padding margin long strip",
                padding_row.into_any_element(),
            ));
            reading_rows.push((
                "split wide pages long strip vertical spreads",
                webtoon_split_row.into_any_element(),
            ));
            if split_wide_vertical || searching {
                reading_rows.push((
                    "split order invert wide spreads long strip vertical",
                    webtoon_split_invert_row.into_any_element(),
                ));
            }
            reading_rows.push((
                "double tap zoom long strip webtoon",
                webtoon_dtap_row.into_any_element(),
            ));
            reading_rows.push((
                "disable zoom out long strip webtoon",
                webtoon_no_zoom_out_row.into_any_element(),
            ));
        }
        reading_rows.push((
            "crop borders trim margins paged long strip",
            crop_row.into_any_element(),
        ));
        if paged_mode {
            reading_rows.push((
                "split wide pages spreads single",
                split_row.into_any_element(),
            ));
            if split_wide {
                reading_rows.push((
                    "split order invert wide spreads",
                    split_invert_row.into_any_element(),
                ));
            }
        }
        if paged_mode || searching {
            reading_rows.push((
                "animate page transitions slide swipe paged turn",
                page_transitions_row.into_any_element(),
            ));
        }
        reading_rows.push((
            "scrubber position bottom left right auto",
            scrubber_pos_row.into_any_element(),
        ));
        if scrubber_pos != crate::store::ScrubberPosition::Bottom {
            reading_rows.push((
                "scrubber height length vertical",
                scrubber_height_row.into_any_element(),
            ));
        }
        reading_rows.push((
            "tap zones paged preset custom",
            tap_zones_row.into_any_element(),
        ));
        reading_rows.push((
            "invert tap zones paged horizontal vertical",
            tap_invert_row.into_any_element(),
        ));
        reading_rows.push((
            "tap zones long strip vertical preset custom",
            vert_tap_zones_row.into_any_element(),
        ));
        reading_rows.push((
            "invert tap zones long strip vertical",
            vert_tap_invert_row.into_any_element(),
        ));
        reading_rows.push((
            "show tap zones always open guide",
            tap_show_row.into_any_element(),
        ));
        reading_rows.push((
            "long tap menu page actions export save cover",
            long_tap_row.into_any_element(),
        ));
        reading_rows.push((
            "export folder downloads save page spread cover directory path",
            export_dir_row.into_any_element(),
        ));
        reading_rows.push((
            "save pages in series folders export subfolder manga",
            folder_per_manga_row.into_any_element(),
        ));
        reading_rows.push((
            "default zoom reader scale percent",
            default_zoom.into_any_element(),
        ));
        reading_rows.push((
            "mouse wheel distance scroll notch percent",
            wheel_distance.into_any_element(),
        ));
        reading_rows.push(("fullscreen window", fullscreen.into_any_element()));
        reading_rows.push((
            "reader background theme black gray white automatic auto",
            bg_row.into_any_element(),
        ));
        reading_rows.push((
            "auto scroll autoscroll interval speed",
            autoscroll_interval_row.into_any_element(),
        ));
        reading_rows.push((
            "smooth auto scroll autoscroll webtoon",
            smooth_autoscroll_row.into_any_element(),
        ));
        reading_rows.push((
            "show page number counter hud",
            page_num_row.into_any_element(),
        ));
        if show_page_num || searching {
            reading_rows.push((
                "page number position counter hud corner top bottom left right center",
                page_num_pos_row.into_any_element(),
            ));
        }
        reading_rows.push((
            "keep screen on awake dim lock sleep",
            awake_row.into_any_element(),
        ));
        reading_rows.push((
            "scroll wheel turns pages smooth paged",
            wheel_turn_row.into_any_element(),
        ));
        if wheel_turn || searching {
            reading_rows.push((
                "invert scroll wheel direction reverse turns pages",
                wheel_invert_row.into_any_element(),
            ));
            reading_rows.push((
                "scroll wheel sensitivity threshold notches speed turns pages",
                wheel_sens_row.into_any_element(),
            ));
        }
        reading_rows.push(("eink e-ink flash page change", flash_row.into_any_element()));
        if flash_on {
            reading_rows.push((
                "eink e-ink flash duration ms",
                flash_duration_row.into_any_element(),
            ));
            reading_rows.push((
                "eink e-ink flash interval turns",
                flash_interval_row.into_any_element(),
            ));
            reading_rows.push((
                "eink e-ink flash color black white",
                flash_color_row.into_any_element(),
            ));
        }
        reading_rows.push((
            "bottom bar position toolbar top left right side vertical",
            bar_pos_row.into_any_element(),
        ));
        reading_rows.push((
            "bottom bar size width height dimensions toolbar px auto",
            bar_size_row.into_any_element(),
        ));
        reading_rows.push((
            "bottom bar controls toolbar chapters mode layout spacing zoom",
            bar_row.into_any_element(),
        ));
        reading_rows.push((
            "skip read filtered duplicate chapters scanlator",
            skip_row.into_any_element(),
        ));
        reading_rows.push((
            "always show chapter transition card boundary between chapters",
            chapter_transition_row.into_any_element(),
        ));
        reading_rows.push((
            "custom brightness dimming color filter",
            brightness_enable_row.into_any_element(),
        ));
        if filter.custom_brightness {
            reading_rows.push((
                "brightness slider dim dimming color filter",
                brightness_slider_row.into_any_element(),
            ));
        }
        reading_rows.push((
            "color filter rgba tint overlay",
            filter_enable_row.into_any_element(),
        ));
        if filter.enabled {
            reading_rows.push((
                "color filter presets warm sepia cool rgba",
                filter_presets_row.into_any_element(),
            ));
            reading_rows.push((
                "color filter red green blue alpha rgba sliders",
                filter_rgba_row.into_any_element(),
            ));
            reading_rows.push((
                "color filter blend mode multiply screen overlay lighten darken",
                filter_blend_row.into_any_element(),
            ));
        }
        reading_rows.push((
            "grayscale black white color filter",
            grayscale_row.into_any_element(),
        ));
        reading_rows.push((
            "invert colors color filter negative",
            invert_row.into_any_element(),
        ));
        let visible_reading = if searching || active_tab == SettingsTab::Reading {
            filter_rows("Reading", reading_rows)
        } else {
            vec![]
        };
        let show_reading = !visible_reading.is_empty();

        let visible_library_display = if searching || active_tab == SettingsTab::Library {
            filter_rows(
                "Library display",
                vec![
                    (
                        "open nano-tail on startup launch initial screen category library updates history sources",
                        start_on_row.into_any_element(),
                    ),
                    (
                        "display mode grid list compact comfortable cover only",
                        library_display_row.into_any_element(),
                    ),
                    (
                        "cover badges unread downloaded local language",
                        library_badges_row.into_any_element(),
                    ),
                    (
                        "source icon badge cover bottom right library",
                        source_icon_row.into_any_element(),
                    ),
                    (
                        "source buttons library header continue reading shortcuts pinned only all",
                        library_source_buttons_row.into_any_element(),
                    ),
                    (
                        "hide komga source name prefix custom names",
                        hide_komga_row.into_any_element(),
                    ),
                    (
                        "count hidden scanlators unread read chapters",
                        count_hidden_row.into_any_element(),
                    ),
                    (
                        "continue reading bar shelf hide show recent library",
                        continue_reading_row.into_any_element(),
                    ),
                ],
            )
        } else {
            vec![]
        };
        let show_library_display = !visible_library_display.is_empty();

        let visible_downloads = if searching || active_tab == SettingsTab::Library {
            filter_rows(
                "Downloads",
                vec![
                    (
                        "download new chapters auto download",
                        downloads.into_any_element(),
                    ),
                    ("unread only auto download", unread_row.into_any_element()),
                    (
                        "download in categories include auto",
                        include_cats.into_any_element(),
                    ),
                    (
                        "skip categories exclude auto download",
                        skip_cats.into_any_element(),
                    ),
                    (
                        "downloads folder location directory path",
                        location.into_any_element(),
                    ),
                    ("download format cbz pages archive", kind.into_any_element()),
                    (
                        "chapter filename hash url collision",
                        hash_row.into_any_element(),
                    ),
                    ("download slots concurrent", slots_row.into_any_element()),
                    (
                        "sources at once parallel concurrent download speed",
                        sources_limit.into_any_element(),
                    ),
                    (
                        "pages at once parallel concurrent download speed",
                        pages_limit.into_any_element(),
                    ),
                    ("speed limit rate kib mib", speed_row.into_any_element()),
                    ("download ahead queue reading", ahead_row.into_any_element()),
                    (
                        "remove after read delete",
                        remove_read_row.into_any_element(),
                    ),
                    (
                        "also remove bookmarked delete",
                        remove_bookmarked_row.into_any_element(),
                    ),
                    (
                        "remove n before offset delete",
                        remove_offset_row.into_any_element(),
                    ),
                    (
                        "excluded categories remove delete",
                        exclude_cats.into_any_element(),
                    ),
                ],
            )
        } else {
            vec![]
        };
        let show_downloads = !visible_downloads.is_empty();

        let mut update_rows = vec![
            (
                "check new chapters interval launch hours weekly",
                interval_row.into_any_element(),
            ),
            (
                "smart update rules skip unread unstarted completed",
                smart_update_row.into_any_element(),
            ),
            (
                "updates badge sidebar unread count",
                updates_badge_row.into_any_element(),
            ),
            (
                "desktop notifications system alerts new chapters updates",
                updates_notify_row.into_any_element(),
            ),
            (
                "refresh library now manual check",
                refresh_library_row.into_any_element(),
            ),
            (
                "update in categories include",
                upd_include_cats.into_any_element(),
            ),
            (
                "skip categories exclude update",
                upd_exclude_cats.into_any_element(),
            ),
        ];
        if crate::background::is_supported() {
            update_rows.push((
                "background service systemd timer gaming mode daemon auto update download flatpak",
                bg_service_row.into_any_element(),
            ));
            if self.bg_units_written || bg_enabled || searching {
                update_rows.push((
                    "pause skip while gaming cpu busy pressure background",
                    bg_skip_busy_row.into_any_element(),
                ));
            }
        }
        let visible_library_updates = if searching || active_tab == SettingsTab::Library {
            filter_rows("Library updates", update_rows)
        } else {
            vec![]
        };
        let show_library_updates = !visible_library_updates.is_empty();

        let any_shown = show_appearance
            || show_fonts
            || show_reading
            || show_categories
            || show_library_display
            || show_downloads
            || show_library_updates
            || show_nsfw
            || show_tracking
            || show_sync
            || show_backup
            || show_privacy
            || show_updates
            || show_cloudflare
            || show_torrserver
            || show_network
            || show_maintenance
            || show_troubleshooting
            || show_storage
            || show_memory;

        let search_bar = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(u(8.))
            .child(div().w(u(280.)).child(self.search.clone()))
            .when(searching, |d| {
                d.child(
                    small_button("settings-search-clear", "Clear", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.search.update(cx, |i, cx| i.clear(cx));
                            cx.notify();
                        },
                    )),
                )
            });

        let tab_btn = |id: &'static str, label: &'static str, tab: SettingsTab| {
            let active = !searching && active_tab == tab;
            div()
                .id(id)
                .h(u(crate::chip_height()))
                .px(u(14.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(u(14.))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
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
                .hover(|s| s.text_color(rgb(crate::theme().on_surface)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    if !this.search.read(cx).text.is_empty() {
                        this.search.update(cx, |i, cx| i.clear(cx));
                    }
                    cx.notify();
                }))
                .child(label)
        };
        let tabs = div()
            .w_full()
            .mt(u(14.))
            .border_b_1()
            .border_color(rgb(crate::theme().outline_variant))
            .flex()
            .flex_wrap()
            .gap(u(4.))
            .child(tab_btn(
                "settings-tab-appearance",
                "Appearance",
                SettingsTab::Appearance,
            ))
            .child(tab_btn(
                "settings-tab-reading",
                "Reading",
                SettingsTab::Reading,
            ))
            .child(tab_btn(
                "settings-tab-library",
                "Library",
                SettingsTab::Library,
            ))
            .child(tab_btn(
                "settings-tab-services",
                "Services",
                SettingsTab::Services,
            ))
            .child(tab_btn(
                "settings-tab-advanced",
                "Advanced",
                SettingsTab::Advanced,
            ));

        div()
            .relative()
            .size_full()
            .child(
                div()
                    .id("settings")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .px(u(crate::page_pad()))
                    .pt(u(28.))
                    .pb(u(40.))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .child(heading("Settings", ""))
                            .child(search_bar),
                    )
                    .child(tabs)
                    .when(show_appearance, |d| {
                        d.child(section("Appearance")).child(appearance)
                    })
                    .when(show_reading, |d| {
                        d.child(section("Reading")).children(visible_reading)
                    })
                    .when(show_fonts, |d| {
                        d.child(section("Fonts"))
                            .child(
                                div()
                                    .w_full()
                                    .border_t_1()
                                    .border_color(rgb(crate::theme().outline_variant))
                                    .children(font_rows),
                            )
                            .child(fonts_note)
                    })
                    .when(show_categories, |d| {
                        d.child(section("Categories")).child(categories)
                    })
                    .when(show_library_display, |d| {
                        d.child(section("Library display"))
                            .children(visible_library_display)
                    })
                    .when(show_downloads, |d| {
                        d.child(section("Downloads")).children(visible_downloads)
                    })
                    .when(show_library_updates, |d| {
                        d.child(section("Library updates"))
                            .children(visible_library_updates)
                    })
                    .when(show_nsfw, |d| {
                        d.child(section("NSFW"))
                            .child(nsfw_rows)
                            .child(nsfw_categories)
                            .child(nsfw_note)
                    })
                    .when(show_tracking, |d| {
                        d.child(section("Tracking")).child(tracking)
                    })
                    .when(show_sync, |d| d.child(section("Sync")).child(sync))
                    .when(show_backup, |d| d.child(section("Backup")).child(backup))
                    .when(show_privacy, |d| {
                        d.child(section("Privacy")).child(privacy_row)
                    })
                    .when(show_updates, |d| d.child(section("Updates")).child(updates))
                    .when(show_cloudflare, |d| {
                        d.child(section("Cloudflare")).child(cloudflare)
                    })
                    .when(show_torrserver, |d| {
                        d.child(section("Torrent server")).child(torrserver)
                    })
                    .when(show_network, |d| d.child(section("Network")).child(network))
                    .when(show_maintenance, |d| {
                        d.child(section("Maintenance")).child(maintenance)
                    })
                    .when(show_troubleshooting, |d| {
                        d.child(section("Troubleshooting")).child(troubleshooting)
                    })
                    .when(show_storage, |d| {
                        d.child(section("Storage")).child(storage).child(pages)
                    })
                    .when(show_memory, |d| d.child(section("Memory")).child(heap))
                    .when(searching && !any_shown, |d| {
                        d.child(
                            div()
                                .pt(u(28.))
                                .text_size(u(14.))
                                .text_color(rgb(crate::theme().on_surface_variant))
                                .child(format!("No settings match \"{query}\"")),
                        )
                    }),
            )
            .child(crate::scrollbar::vertical(
                "settings-sb",
                crate::scrollbar::ScrollTarget::Handle(self.scroll.clone()),
                gpui::px(0.),
            ))
    }
}

fn section(title: &'static str) -> Div {
    div()
        .pt(u(28.))
        .pb(u(10.))
        .text_size(u(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(crate::theme().body))
        .child(title)
}

fn icon_tile(icon: &'static str, size: f32) -> Div {
    let icon = gpui::svg()
        .path(icon)
        .size(u(size))
        .text_color(rgb(crate::theme().on_surface_variant));
    div()
        .flex_none()
        .size(u(34.))
        .rounded(u(8.))
        .bg(rgb(crate::theme().surface_container_highest))
        .flex()
        .items_center()
        .justify_center()
        .child(icon)
}

fn status_pill(text: impl Into<SharedString>, dot: u32) -> Div {
    div()
        .min_w_0()
        .max_w(u(320.))
        .h(u(24.))
        .px(u(10.))
        .rounded(u(12.))
        .border_1()
        .border_color(rgb(crate::theme().outline))
        .flex()
        .items_center()
        .gap(u(6.))
        .text_size(u(12.))
        .text_color(rgb(crate::theme().on_surface_variant))
        .child(div().flex_none().size(u(6.)).rounded(u(3.)).bg(rgb(dot)))
        .child(div().min_w_0().truncate().child(text.into()))
}

fn icon_action(
    id: impl Into<gpui::ElementId>,
    icon: &'static str,
    text: &'static str,
    filled: bool,
) -> Stateful<Div> {
    let ink = if filled {
        crate::theme().background
    } else {
        crate::theme().on_surface
    };
    let h = crate::chip_height();
    div()
        .id(id)
        .flex_none()
        .h(u(h))
        .px(u(14.))
        .rounded(u(h * 0.5))
        .flex()
        .items_center()
        .gap(u(8.))
        .border_1()
        .text_size(u(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(ink))
        .cursor_pointer()
        .map(|d| match filled {
            true => d
                .bg(rgb(crate::theme().primary))
                .border_color(rgb(crate::theme().primary))
                .hover(|s| s.bg(rgb(crate::theme().primary_text))),
            false => d
                .bg(rgb(crate::theme().surface_container))
                .border_color(rgb(crate::theme().outline))
                .hover(|s| s.bg(rgb(crate::theme().surface_container_highest))),
        })
        .when(!icon.is_empty(), |d| {
            d.child(
                gpui::svg()
                    .path(icon)
                    .flex_none()
                    .size(u(15.))
                    .text_color(rgb(ink)),
            )
        })
        .child(text)
}

/// A number with a minus and a plus. Faded when unused.
fn stepper(
    id: &'static str,
    n: u32,
    max: u32,
    faded: bool,
    set: impl Fn(u32, &mut gpui::App) + Clone + 'static,
) -> gpui::Div {
    let side = |i: usize, icon: &'static str, to: u32| {
        let set = set.clone();
        let ends = !faded && !(1..=max).contains(&to);
        div()
            .id((id, i))
            .w(u(34.))
            .h_full()
            .rounded(u(15.))
            .flex()
            .items_center()
            .justify_center()
            .child(
                gpui::svg()
                    .path(icon)
                    .size(u(14.))
                    .text_color(rgb(crate::theme().on_surface_variant)),
            )
            .when(ends, |d| d.opacity(0.35))
            .when(!ends, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(rgb(crate::theme().surface_container_highest)))
                    .on_click(move |_, _, cx| set(if faded { n } else { to }, cx))
            })
    };
    div()
        .h(u(30.))
        .rounded(u(15.))
        .flex()
        .items_center()
        .border_1()
        .border_color(rgb(crate::theme().outline))
        .when(faded, |d| d.opacity(0.45))
        .child(side(0, "icons/minus.svg", n.saturating_sub(1)))
        .child(
            div()
                .w(u(28.))
                .flex()
                .justify_center()
                .text_size(u(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(n.to_string()),
        )
        .child(side(1, "icons/plus.svg", n + 1))
}

/// Saves a download setting and applies it to the queue straight away.
fn set_downloads(
    store: &Entity<Store>,
    cx: &mut gpui::App,
    f: impl FnOnce(&mut crate::store::Prefs),
) {
    store.update(cx, |s, cx| s.edit_prefs(cx, f));
    let (dir, format, speed, slots, hash, dl_sources, dl_pages) = {
        let p = store.read(cx).prefs();
        (
            p.download_dir.clone(),
            p.download_format,
            p.download_speed_limit,
            p.download_slots,
            p.download_filename_hash,
            p.download_sources,
            p.download_pages,
        )
    };
    crate::downloads::apply(&dir, format);
    crate::downloads::set_speed(speed);
    crate::downloads::set_hash(hash);
    if dl_sources.is_some() || dl_pages.is_some() {
        crate::downloads::set_limits(dl_sources, dl_pages);
        crate::downloads::get(cx).update(cx, |d, cx| d.next(cx));
    } else {
        crate::downloads::get(cx).update(cx, |d, cx| d.set_slots(slots, cx));
    }
}

/// A checkbox row. A nested one is a compact line with its note beside the title. A locked one shows its state greyed out and can't be changed.
fn checkbox(
    id: impl Into<gpui::ElementId>,
    title: impl Into<gpui::SharedString>,
    note: &'static str,
    on: bool,
    locked: bool,
    nested: bool,
) -> gpui::Stateful<gpui::Div> {
    let line = u(22.);
    let title: gpui::SharedString = title.into();
    div()
        .id(id)
        .py(u(if nested { 5. } else { 6. }))
        .flex()
        .items_start()
        .gap(u(12.))
        .when(locked, |d| d.opacity(0.45))
        .when(!locked, |d| d.cursor_pointer())
        .child(
            div().flex_none().h(line).flex().items_center().child(
                div()
                    .size(u(18.))
                    .rounded(u(5.))
                    .border_1()
                    .border_color(rgb(if on {
                        crate::theme().primary
                    } else {
                        crate::theme().on_surface_variant
                    }))
                    .when(on, |d| d.bg(rgb(crate::theme().primary)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(on, |d| {
                        d.child(crate::check(13., crate::theme().background))
                    }),
            ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(u(1.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(u(10.))
                        .line_height(line)
                        .child(
                            div()
                                .text_size(u(if nested { 14. } else { 15. }))
                                .font_weight(if nested {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::SEMIBOLD
                                })
                                .child(title),
                        )
                        .when(nested && !note.is_empty(), |d| {
                            d.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(u(12.5))
                                    .text_color(rgb(crate::theme().on_surface_faint))
                                    .child(note),
                            )
                        }),
                )
                .when(!nested && !note.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(u(13.))
                            .text_color(rgb(crate::theme().on_surface_variant))
                            .child(note),
                    )
                }),
        )
}

fn row_matches(query: &str, section_title: &str, row_keywords: &str) -> bool {
    section_matches(query, section_title, row_keywords)
}

fn section_matches(query: &str, title: &str, keywords: &str) -> bool {
    let tokens: Vec<String> = query.split_whitespace().map(|t| t.to_lowercase()).collect();
    if tokens.is_empty() {
        return true;
    }
    let haystack = format!("{} {}", title.to_lowercase(), keywords.to_lowercase());
    tokens.iter().all(|t| haystack.contains(t))
}

fn wheel_hs(pos: Point<Pixels>, bounds: Bounds<Pixels>) -> (f32, f32) {
    let cx = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
    let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
    let radius = (f32::from(bounds.size.width).min(f32::from(bounds.size.height)) * 0.5).max(1.0);
    let dx = f32::from(pos.x) - cx;
    let dy = f32::from(pos.y) - cy;
    let sat = ((dx * dx + dy * dy).sqrt() / radius).clamp(0.0, 1.0);
    let hue = if sat <= 1e-4 {
        0.0
    } else {
        dy.atan2(dx).to_degrees().rem_euclid(360.0)
    };
    (hue, sat)
}

fn color_wheel_image() -> Arc<RenderImage> {
    static WHEEL: OnceLock<Arc<RenderImage>> = OnceLock::new();
    WHEEL
        .get_or_init(|| {
            let size = 160u32;
            let center = size as f32 * 0.5;
            let radius = center - 1.5;
            let img = image::RgbaImage::from_fn(size, size, |x, y| {
                let dx = x as f32 + 0.5 - center;
                let dy = y as f32 + 0.5 - center;
                let dist = (dx * dx + dy * dy).sqrt();
                let alpha = (radius - dist + 0.5).clamp(0.0, 1.0);
                if alpha <= 0.0 {
                    return image::Rgba([0, 0, 0, 0]);
                }
                let sat = (dist / radius).min(1.0);
                let hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                let rgb = crate::theme::hsv_to_rgb(hue, sat, 1.0);
                let r = ((rgb >> 16) & 0xFF) as u8;
                let g = ((rgb >> 8) & 0xFF) as u8;
                let b = (rgb & 0xFF) as u8;
                let a = (alpha * 255.0).round() as u8;
                // GPUI uploads RenderImage frames in BGRA order.
                image::Rgba([b, g, r, a])
            });
            Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::{row_matches, section_matches, wheel_hs};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn settings_search_matches_tokens_case_insensitively() {
        assert!(section_matches("", "Reading", "scrubber tap zones"));
        assert!(section_matches("   ", "Reading", "scrubber tap zones"));
        assert!(section_matches("TAP", "Reading", "scrubber tap zones"));
        assert!(section_matches(
            "scrubber height",
            "Reading",
            "scrubber position height"
        ));
        assert!(!section_matches(
            "scrubber solver",
            "Reading",
            "scrubber position height"
        ));

        // Row-level filtering surfaces only matching rows (e.g. "scroll") inside Reading.
        assert!(row_matches(
            "scroll",
            "Reading",
            "scroll wheel turns pages smooth paged"
        ));
        assert!(row_matches(
            "scroll",
            "Reading",
            "scroll wheel sensitivity threshold notches speed turns pages"
        ));
        assert!(!row_matches(
            "scroll",
            "Reading",
            "tap zones paged preset custom"
        ));
        assert!(!row_matches(
            "scroll",
            "Reading",
            "color filter rgba tint overlay"
        ));
    }

    #[test]
    fn wheel_hs_maps_polar_coordinates_and_clamps() {
        let bounds = Bounds::new(point(px(10.), px(20.)), size(px(160.), px(160.)));
        let (h_c, s_c) = wheel_hs(point(px(90.), px(100.)), bounds);
        assert_eq!(h_c, 0.0);
        assert!(s_c < 1e-4);

        let (h_right, s_right) = wheel_hs(point(px(170.), px(100.)), bounds);
        assert!(h_right.abs() < 1e-3 || (h_right - 360.0).abs() < 1e-3);
        assert!((s_right - 1.0).abs() < 1e-3);

        let (h_bottom, s_bottom) = wheel_hs(point(px(90.), px(180.)), bounds);
        assert!((h_bottom - 90.0).abs() < 1e-3);
        assert!((s_bottom - 1.0).abs() < 1e-3);

        let (_, s_out) = wheel_hs(point(px(400.), px(100.)), bounds);
        assert_eq!(s_out, 1.0);
    }
}
