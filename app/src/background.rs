//! Headless background library update check, auto-downloader, and Linux systemd --user service units.

use crate::downloads;
use crate::extensions;
use crate::host::{Host, HostError};
use crate::library;
use crate::local;
use crate::solver;
use crate::store::{Store, now_ms};
use crate::{Source, page_cache};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const SERVICE_NAME: &str = "nano-tail-updater.service";
pub const TIMER_NAME: &str = "nano-tail-updater.timer";
pub const ENABLE_CMD: &str =
    "systemctl --user daemon-reload && systemctl --user enable --now nano-tail-updater.timer";
pub const DISABLE_CMD: &str = "systemctl --user disable --now nano-tail-updater.timer";

const GUI_LOCK: &str = "nano-gui.lock";
const BG_LOCK: &str = "nano-bg.lock";
const STATUS_FILE: &str = "background-status.json";
const MAX_CPU_PSI_AVG60: f32 = 35.0;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct BackgroundStatus {
    pub last_run_at: i64,
    pub checked: usize,
    pub updated: usize,
    pub downloaded: usize,
    pub failed: usize,
    pub note: String,
}

pub fn read_status(data_dir: &Path) -> Option<BackgroundStatus> {
    let bytes = std::fs::read(data_dir.join(STATUS_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_status(data_dir: &Path, status: &BackgroundStatus) {
    let path = data_dir.join(STATUS_FILE);
    let tmp = path.with_extension("json.tmp");
    if let Ok(json) = serde_json::to_vec_pretty(status)
        && std::fs::write(&tmp, json).is_ok()
    {
        let _ = std::fs::rename(&tmp, &path);
    }
}

/// Acquires an exclusive advisory lock held for the lifetime of the GUI session.
pub fn acquire_gui_lock(data_dir: &Path) -> Option<File> {
    acquire_lock(&data_dir.join(GUI_LOCK))
}

fn acquire_bg_lock(data_dir: &Path) -> Option<File> {
    acquire_lock(&data_dir.join(BG_LOCK))
}

fn acquire_lock(path: &Path) -> Option<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(path)
        .ok()?;
    match file.try_lock() {
        Ok(()) => Some(file),
        Err(_) => None,
    }
}

/// Returns `true` when another process currently holds `nano-gui.lock`.
pub fn is_gui_running(data_dir: &Path) -> bool {
    let Ok(file) = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(data_dir.join(GUI_LOCK))
    else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

/// Parses the 1-minute CPU stall percentage from `/proc/pressure/cpu`.
fn parse_cpu_psi_avg60(text: &str) -> Option<f32> {
    let line = text.lines().find(|l| l.starts_with("some "))?;
    for token in line.split_whitespace() {
        if let Some(val) = token.strip_prefix("avg60=") {
            return val.parse::<f32>().ok();
        }
    }
    None
}

fn cpu_is_busy() -> bool {
    std::fs::read_to_string("/proc/pressure/cpu")
        .ok()
        .and_then(|s| parse_cpu_psi_avg60(&s))
        .is_some_and(|avg| avg > MAX_CPU_PSI_AVG60)
}

pub fn is_supported() -> bool {
    cfg!(target_os = "linux")
}

pub fn is_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

pub fn unit_dir() -> Result<PathBuf, String> {
    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(xdg).join("systemd/user"));
        }
        let home =
            std::env::home_dir().ok_or_else(|| "Could not find HOME directory".to_string())?;
        Ok(home.join(".config/systemd/user"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("Background systemd units are only supported on Linux".to_string())
    }
}

pub fn unit_files_exist() -> bool {
    let Ok(dir) = unit_dir() else {
        return false;
    };
    dir.join(SERVICE_NAME).is_file() && dir.join(TIMER_NAME).is_file()
}

fn exec_start_command() -> Result<String, String> {
    if is_flatpak() {
        return Ok(format!(
            "/usr/bin/flatpak run --die-with-parent --command=nano-tail {} --background-update",
            crate::APP_ID
        ));
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve Nano-Tail binary path: {e}"))?;
    let exe_str = exe.to_string_lossy();
    if exe_str.contains(' ') {
        Ok(format!("\"{exe_str}\" --background-update"))
    } else {
        Ok(format!("{exe_str} --background-update"))
    }
}

fn service_unit_contents(exec_start: &str) -> String {
    format!(
        "[Unit]\n\
Description=Nano-Tail background library update check and downloader\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=oneshot\n\
UnsetEnvironment=DISPLAY WAYLAND_DISPLAY\n\
ExecStart={exec_start}\n\
Nice=15\n\
IOSchedulingClass=idle\n\
CPUQuota=50%\n\
MemoryHigh=1536M\n\
TimeoutStartSec=30m\n\
KillMode=control-group\n"
    )
}

fn timer_unit_contents() -> String {
    format!(
        "[Unit]\n\
Description=Run Nano-Tail background library update check hourly\n\
\n\
[Timer]\n\
OnBootSec=5min\n\
OnUnitActiveSec=1h\n\
RandomizedDelaySec=2min\n\
Persistent=true\n\
Unit={SERVICE_NAME}\n\
\n\
[Install]\n\
WantedBy=timers.target\n"
    )
}

pub fn write_unit_files() -> Result<PathBuf, String> {
    if !is_supported() {
        return Err("Background systemd units are only supported on Linux".into());
    }
    let dir = unit_dir()?;
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    let exec = exec_start_command()?;
    std::fs::write(dir.join(SERVICE_NAME), service_unit_contents(&exec))
        .map_err(|e| format!("Failed to write {SERVICE_NAME}: {e}"))?;
    std::fs::write(dir.join(TIMER_NAME), timer_unit_contents())
        .map_err(|e| format!("Failed to write {TIMER_NAME}: {e}"))?;
    Ok(dir)
}

pub fn remove_unit_files() -> Result<(), String> {
    let dir = unit_dir()?;
    for name in [TIMER_NAME, SERVICE_NAME] {
        let p = dir.join(name);
        if p.exists() {
            std::fs::remove_file(&p)
                .map_err(|e| format!("Failed to remove {}: {e}", p.display()))?;
        }
    }
    Ok(())
}

/// Checks whether the timer is enabled on native Linux installs; returns `None` inside Flatpak.
pub fn is_timer_enabled_native() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        if is_flatpak() || !unit_files_exist() {
            return None;
        }
        let out = std::process::Command::new("systemctl")
            .args(["--user", "is-enabled", TIMER_NAME])
            .output()
            .ok()?;
        Some(out.status.success())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

pub fn enable_native() -> Result<(), String> {
    let _dir = write_unit_files()?;
    if is_flatpak() {
        return Ok(());
    }
    run_systemctl(&["--user", "daemon-reload"])?;
    run_systemctl(&["--user", "enable", "--now", TIMER_NAME])?;
    Ok(())
}

pub fn disable_native() -> Result<(), String> {
    if !is_flatpak() {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "disable", "--now", TIMER_NAME])
            .output();
    }
    remove_unit_files()?;
    if !is_flatpak() {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output();
    }
    Ok(())
}

pub fn start_native_now() -> Result<(), String> {
    if is_flatpak() {
        return Err(
            "Run systemctl --user from the host terminal when installed via Flatpak".into(),
        );
    }
    run_systemctl(&["--user", "start", SERVICE_NAME])
}

#[cfg(target_os = "linux")]
fn run_systemctl(args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new("systemctl")
        .args(args)
        .output()
        .map_err(|e| format!("Failed to run systemctl: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("systemctl exited with {}", out.status)
        } else {
            err
        })
    }
}

#[cfg(not(target_os = "linux"))]
fn run_systemctl(_args: &[&str]) -> Result<(), String> {
    Err("systemctl is only supported on Linux".into())
}

async fn headless_call(
    host: &Arc<Host>,
    source: &Source,
    op: &str,
    mut params: Value,
) -> Result<Value, String> {
    if source.id == local::ID {
        return local::handle(op, params);
    }
    params["source"] = source.id.clone().into();
    let mut first = host.call(op, params.clone()).await;
    for _ in 0..60 {
        match &first {
            Err(e) if e.to_string().contains("must not be called concurrently") => {
                std::thread::sleep(std::time::Duration::from_millis(500));
                first = host.call(op, params.clone()).await;
            }
            _ => break,
        }
    }
    match first {
        Ok(v) => Ok(v),
        Err(HostError::Challenge { url, .. }) => {
            if let Some(base) = solver::url().filter(|b| solver::running(b))
                && let Ok(solved) = solver::solve(&base, &url)
            {
                let _ = host.set_cookies(&url, solved.cookies).await;
                let _ = host
                    .call(
                        "setUserAgent",
                        json!({ "url": url, "userAgent": solved.user_agent }),
                    )
                    .await;
                return host.call(op, params).await.map_err(|e| e.to_string());
            }
            Err("Cloudflare challenge (skipped in background)".into())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Runs one headless library update check and auto-download pass.
pub fn run_update(data_dir: PathBuf, force: bool) -> i32 {
    let Some(_bg_lock) = acquire_bg_lock(&data_dir) else {
        return 0;
    };
    if is_gui_running(&data_dir) {
        write_status(
            &data_dir,
            &BackgroundStatus {
                last_run_at: now_ms(),
                checked: 0,
                updated: 0,
                downloaded: 0,
                failed: 0,
                note: "Skipped (Nano-Tail is open)".into(),
            },
        );
        return 0;
    }

    let store = Store::load(data_dir.join("library.json"));
    let prefs = store.prefs().clone();
    let now = now_ms();
    if !force {
        let hours = if prefs.library_update_interval_hours > 0 {
            prefs.library_update_interval_hours
        } else {
            12
        };
        if now - prefs.library_update_check < hours * 3_600_000 {
            return 0;
        }
        if prefs.background_skip_busy && cpu_is_busy() {
            write_status(
                &data_dir,
                &BackgroundStatus {
                    last_run_at: now,
                    checked: 0,
                    updated: 0,
                    downloaded: 0,
                    failed: 0,
                    note: "Skipped while system is busy".into(),
                },
            );
            return 0;
        }
    }

    let targets: Vec<_> = store
        .library()
        .into_iter()
        .filter(|s| {
            !prefs.disabled_sources.iter().any(|id| id == &s.source)
                && library::should_update_series(
                    s,
                    &prefs.library_update_include,
                    &prefs.library_update_exclude,
                    prefs.update_skip_unread,
                    prefs.update_skip_unstarted,
                    prefs.update_skip_completed,
                )
        })
        .cloned()
        .collect();

    if targets.is_empty() {
        let _ = Store::save_background_update(&data_dir, now, &[]);
        write_status(
            &data_dir,
            &BackgroundStatus {
                last_run_at: now,
                checked: 0,
                updated: 0,
                downloaded: 0,
                failed: 0,
                note: "No eligible series to check".into(),
            },
        );
        return 0;
    }

    downloads::set_dir(data_dir.join("downloads"));
    downloads::apply(&prefs.download_dir, prefs.download_format);
    downloads::set_hash(prefs.download_filename_hash);
    downloads::set_speed(prefs.download_speed_limit);
    downloads::clear_scratch();
    local::set_dir(data_dir.join("local"));
    page_cache::set_dir(data_dir.join("pages"));
    solver::set_url(store.solver_url());
    solver::set_enabled(prefs.solver_enabled);
    solver::set_timeout_secs(prefs.solver_timeout_secs);
    crate::torrserver::configure(
        data_dir.join("torrserver"),
        prefs.torrserver_enabled,
        prefs.torrserver_port,
    );
    struct TorrServerGuard;
    impl Drop for TorrServerGuard {
        fn drop(&mut self) {
            crate::torrserver::stop();
        }
    }
    let _torrserver_guard = TorrServerGuard;
    jxl_oxide::integration::register_image_decoding_hook();

    let heap_mb = prefs.host_heap_mb.unwrap_or_else(crate::host::auto_heap_mb);
    let host = match Host::spawn(&crate::host::host_bin(), &data_dir.join("host"), heap_mb) {
        Ok(h) => h,
        Err(e) => {
            write_status(
                &data_dir,
                &BackgroundStatus {
                    last_run_at: now,
                    checked: 0,
                    updated: 0,
                    downloaded: 0,
                    failed: 0,
                    note: format!("Failed to start extension host: {e}"),
                },
            );
            return 1;
        }
    };

    let untrusted: std::collections::HashSet<String> =
        prefs.untrusted_extensions.iter().cloned().collect();
    let (
        checked,
        updated_chapters,
        jobs,
        failed_checks,
        interrupted,
        new_chapters_total,
        updated_titles,
    ) = futures::executor::block_on(async {
        let (doh_url, doh_bootstrap) = prefs
            .doh_provider
            .preset_config(&prefs.doh_custom_url, &prefs.doh_bootstrap);
        let _ = host
            .set_network_config(
                prefs.custom_user_agent.trim(),
                &doh_url,
                &doh_bootstrap,
                prefs.verbose_logging,
            )
            .await;

        let mut sources: HashMap<String, Source> = HashMap::new();
        let local_info = local::info();
        sources.insert(
            local_info.id.clone(),
            Source {
                host: host.clone(),
                id: local_info.id,
                name: local_info.name,
                lang: local_info.lang,
                base_url: local_info.base_url,
                pkg: local_info.pkg,
                installed: true,
            },
        );
        for (pkg, jar) in extensions::installed(&data_dir) {
            if untrusted.contains(&pkg) {
                continue;
            }
            let key = extensions::key_for(&jar);
            if let Ok(list) = host
                .call("load", json!({ "jar": jar, "signingKey": key }))
                .await
            {
                for s in list.as_array().into_iter().flatten() {
                    let Some(id) = s["id"].as_str() else { continue };
                    let Some(name) = s["name"].as_str() else {
                        continue;
                    };
                    sources.insert(
                        id.to_string(),
                        Source {
                            host: host.clone(),
                            id: id.to_string(),
                            name: name.to_string(),
                            lang: s["lang"].as_str().unwrap_or("").to_string(),
                            base_url: s["baseUrl"].as_str().unwrap_or("").to_string(),
                            pkg: pkg.clone(),
                            installed: true,
                        },
                    );
                }
            }
        }

        let mut checked = 0usize;
        let mut failed_checks = 0usize;
        let mut updated_chapters: Vec<(String, String, Vec<Value>)> = Vec::new();
        let mut jobs: Vec<downloads::Job> = Vec::new();
        let mut interrupted = false;
        let mut new_chapters_total = 0usize;
        let mut updated_titles: Vec<String> = Vec::new();

        for s in targets {
            if is_gui_running(&data_dir) {
                interrupted = true;
                break;
            }
            let Some(source) = sources.get(&s.source).cloned() else {
                continue;
            };
            checked += 1;
            let res = headless_call(
                &host,
                &source,
                "update",
                json!({ "manga": s.manga, "chapters": s.chapters.as_slice(), "needsDetails": false }),
            )
            .await;
            let Ok(v) = res else {
                failed_checks += 1;
                continue;
            };
            let chapters = v["chapters"].as_array().cloned().unwrap_or_default();
            let old_urls: Vec<&str> = s
                .chapters
                .iter()
                .filter_map(|c| c["url"].as_str())
                .collect();
            let new_urls: Vec<&str> = chapters.iter().filter_map(|c| c["url"].as_str()).collect();
            let list_changed = old_urls != new_urls || s.chapters.len() != chapters.len();
            let added_unread = library::count_new_unread_chapters(&s, &chapters);
            let fresh = library::new_chapters_for_download(
                &s,
                &chapters,
                prefs.auto_download,
                prefs.auto_download_unread_only,
                &prefs.auto_download_include,
                &prefs.auto_download_exclude,
            );
            if list_changed {
                updated_chapters.push((source.id.clone(), s.url().to_string(), chapters));
            }
            let title = s.title().to_string();
            if added_unread > 0 {
                new_chapters_total += added_unread;
                if !title.is_empty() && !updated_titles.contains(&title) {
                    updated_titles.push(title.clone());
                }
            }
            for chapter in fresh {
                jobs.push(downloads::Job {
                    source: source.clone(),
                    title: title.clone(),
                    manga: s.manga.clone(),
                    chapter,
                });
            }
        }
        (
            checked,
            updated_chapters,
            jobs,
            failed_checks,
            interrupted,
            new_chapters_total,
            updated_titles,
        )
    });

    if !interrupted && !is_gui_running(&data_dir) {
        let _ = Store::save_background_update(&data_dir, now_ms(), &updated_chapters);
        if prefs.update_notifications && new_chapters_total > 0 {
            crate::notify::send_updates_blocking(new_chapters_total, &updated_titles);
        }
    }

    let mut downloaded = 0usize;
    let mut failed_dl = 0usize;
    if !interrupted && !jobs.is_empty() && !is_gui_running(&data_dir) {
        let queue = Arc::new(Mutex::new(VecDeque::from(jobs)));
        let slots = prefs.download_slots.clamp(1, 5) as usize;
        let counts = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..slots)
                .map(|_| {
                    let queue = queue.clone();
                    let host = host.clone();
                    let data_dir = &data_dir;
                    scope.spawn(move || {
                        let mut ok = 0usize;
                        let mut err = 0usize;
                        loop {
                            if is_gui_running(data_dir) {
                                break;
                            }
                            let job = queue.lock().unwrap().pop_front();
                            let Some(job) = job else { break };
                            let res = futures::executor::block_on(downloads::download_headless(
                                &job,
                                || is_gui_running(data_dir),
                                |op, params| headless_call(&host, &job.source, op, params),
                            ));
                            match res {
                                Ok(()) => ok += 1,
                                Err(_) => err += 1,
                            }
                        }
                        (ok, err)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or((0, 0)))
                .collect::<Vec<_>>()
        });
        for (ok, err) in counts {
            downloaded += ok;
            failed_dl += err;
        }
    }

    let note = if interrupted || is_gui_running(&data_dir) {
        "Stopped early (Nano-Tail opened)".to_string()
    } else if failed_checks + failed_dl > 0 {
        format!("{} failed", failed_checks + failed_dl)
    } else {
        String::new()
    };
    write_status(
        &data_dir,
        &BackgroundStatus {
            last_run_at: now_ms(),
            checked,
            updated: updated_chapters.len(),
            downloaded,
            failed: failed_checks + failed_dl,
            note,
        },
    );
    drop(host);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_and_timer_units_format_flatpak_and_native_commands() {
        let flatpak_unit = service_unit_contents(
            "/usr/bin/flatpak run --die-with-parent --command=nano-tail io.github.aftonstjarna.NanoTail --background-update",
        );
        assert!(flatpak_unit.contains("Type=oneshot"));
        assert!(flatpak_unit.contains("UnsetEnvironment=DISPLAY WAYLAND_DISPLAY"));
        assert!(flatpak_unit.contains("IOSchedulingClass=idle"));
        assert!(
            flatpak_unit.contains(
                "--command=nano-tail io.github.aftonstjarna.NanoTail --background-update"
            )
        );

        let timer = timer_unit_contents();
        assert!(timer.contains("OnBootSec=5min"));
        assert!(timer.contains("OnUnitActiveSec=1h"));
        assert!(timer.contains("Persistent=true"));
        assert!(timer.contains("Unit=nano-tail-updater.service"));
        assert!(timer.contains("WantedBy=timers.target"));
    }

    #[test]
    fn parses_cpu_psi_avg60_and_handles_missing_fields() {
        let busy = "some avg10=42.10 avg60=38.50 avg300=20.00 total=123456\nfull avg10=1.00 avg60=0.50 avg300=0.10 total=999\n";
        assert_eq!(parse_cpu_psi_avg60(busy), Some(38.5));
        assert!(parse_cpu_psi_avg60(busy).is_some_and(|v| v > MAX_CPU_PSI_AVG60));

        let idle = "some avg10=1.20 avg60=4.25 avg300=3.10 total=100\n";
        assert_eq!(parse_cpu_psi_avg60(idle), Some(4.25));
        assert!(parse_cpu_psi_avg60(idle).is_some_and(|v| v <= MAX_CPU_PSI_AVG60));

        assert_eq!(parse_cpu_psi_avg60("full avg60=99.0\n"), None);
        assert_eq!(parse_cpu_psi_avg60(""), None);
    }

    #[test]
    fn gui_lock_detection_and_release() {
        let dir = std::env::temp_dir().join(format!("nano-bg-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert!(!is_gui_running(&dir));
        let lock = acquire_gui_lock(&dir).expect("acquire gui lock");
        assert!(is_gui_running(&dir));
        assert!(acquire_gui_lock(&dir).is_none());
        drop(lock);
        assert!(!is_gui_running(&dir));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_status_round_trips() {
        let dir = std::env::temp_dir().join(format!("nano-bg-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        assert!(read_status(&dir).is_none());
        let st = BackgroundStatus {
            last_run_at: 1_700_000_000_000,
            checked: 42,
            updated: 3,
            downloaded: 7,
            failed: 1,
            note: "1 failed".into(),
        };
        write_status(&dir, &st);
        assert_eq!(read_status(&dir), Some(st));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
