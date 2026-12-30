//! Manages an optional built-in TorrServer process for torrent streaming extensions.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 8090;
const LATEST_RELEASE_API: &str = "https://api.github.com/repos/YouROK/TorrServer/releases/latest";
const RELEASE_DOWNLOAD_PREFIX: &str = "https://github.com/YouROK/TorrServer/releases/download/";

static ENABLED: AtomicBool = AtomicBool::new(true);
static PORT: AtomicU16 = AtomicU16::new(DEFAULT_PORT);
static BASE_DIR: LazyLock<Mutex<Option<PathBuf>>> = LazyLock::new(|| Mutex::new(None));
static START_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));
static STATE: LazyLock<Mutex<RuntimeState>> = LazyLock::new(|| Mutex::new(RuntimeState::default()));

#[derive(Default)]
struct RuntimeState {
    child: Option<Child>,
    child_port: Option<u16>,
    downloading: bool,
    last_error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub running: bool,
    pub managed: bool,
    pub installed: bool,
    pub downloading: bool,
    pub port: u16,
    pub version: Option<String>,
    pub last_error: Option<String>,
}

pub fn configure(base_dir: PathBuf, enabled: bool, port: u16) {
    *BASE_DIR.lock().unwrap() = Some(base_dir);
    set_enabled(enabled);
    set_port(port);
}

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn set_port(port: u16) {
    PORT.store(port.clamp(1024, 65535), Ordering::Relaxed);
}

pub fn port() -> u16 {
    PORT.load(Ordering::Relaxed)
}

fn base_dir() -> Result<PathBuf, String> {
    BASE_DIR
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "TorrServer directory is not configured".to_string())
}

pub fn asset_name_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("linux", "x86_64") => Some("TorrServer-linux-amd64"),
        ("linux", "aarch64") => Some("TorrServer-linux-arm64"),
        ("macos", "x86_64") => Some("TorrServer-darwin-amd64"),
        ("macos", "aarch64") => Some("TorrServer-darwin-arm64"),
        ("windows", "x86_64") | ("windows", "aarch64") => Some("TorrServer-windows-amd64.exe"),
        _ => None,
    }
}

pub fn find_binary(base_dir: &Path) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("NANO_TORRSERVER").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(p);
        if path.is_file() {
            return Some(path);
        }
    }

    let asset = asset_name_for(std::env::consts::OS, std::env::consts::ARCH);

    if let Some(asset_name) = asset {
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let packaged = dir.join("torrserver").join(asset_name);
            if packaged.is_file() {
                return Some(packaged);
            }
        }
        let managed = base_dir.join("bin").join(asset_name);
        if managed.is_file() {
            return Some(managed);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        let exe_name = if cfg!(windows) {
            "torrserver.exe"
        } else {
            "torrserver"
        };
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
            if let Some(asset_name) = asset {
                let candidate = dir.join(asset_name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    None
}

fn parse_release_asset(release_json: &str, asset_name: &str) -> Result<(String, String), String> {
    let v: Value = serde_json::from_str(release_json)
        .map_err(|e| format!("Invalid TorrServer release metadata: {e}"))?;
    let tag = v["tag_name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "TorrServer release metadata is missing tag_name".to_string())?;
    let assets = v["assets"]
        .as_array()
        .ok_or_else(|| "TorrServer release metadata is missing assets".to_string())?;
    let asset = assets
        .iter()
        .find(|a| a["name"].as_str() == Some(asset_name))
        .ok_or_else(|| format!("TorrServer release {tag} has no asset named {asset_name}"))?;
    let url = asset["browser_download_url"]
        .as_str()
        .ok_or_else(|| format!("TorrServer asset {asset_name} is missing download URL"))?;
    if !url.starts_with(RELEASE_DOWNLOAD_PREFIX) {
        return Err(format!("Unexpected TorrServer download URL: {url}"));
    }
    Ok((tag.to_string(), url.to_string()))
}

pub fn probe_echo(port: u16) -> Option<String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(500)))
        .http_status_as_error(false)
        .build();
    let mut res = ureq::Agent::new_with_config(config)
        .get(&format!("http://127.0.0.1:{port}/echo"))
        .call()
        .ok()?;
    if res.status().as_u16() != 200 {
        return None;
    }
    let body = res.body_mut().read_to_string().ok()?;
    Some(body.trim().to_string())
}

pub fn download_latest() -> Result<String, String> {
    let _guard = START_LOCK.lock().unwrap();
    let dir = base_dir()?;
    download_latest_locked(&dir)
}

fn download_latest_locked(base_dir: &Path) -> Result<String, String> {
    let asset_name =
        asset_name_for(std::env::consts::OS, std::env::consts::ARCH).ok_or_else(|| {
            format!(
                "Unsupported platform for built-in TorrServer: {}/{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            )
        })?;

    {
        let mut st = STATE.lock().unwrap();
        st.downloading = true;
        st.last_error = None;
    }

    let result = (|| -> Result<String, String> {
        let meta_agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(20)))
                .build(),
        );
        let mut meta_res = meta_agent
            .get(LATEST_RELEASE_API)
            .header("User-Agent", "nano-tail")
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|e| format!("Failed to check latest TorrServer release: {e}"))?;
        let meta_text = meta_res
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("Failed to read TorrServer release metadata: {e}"))?;
        let (tag, url) = parse_release_asset(&meta_text, asset_name)?;

        let bin_dir = base_dir.join("bin");
        std::fs::create_dir_all(&bin_dir)
            .map_err(|e| format!("Failed to create TorrServer bin folder: {e}"))?;
        let final_path = bin_dir.join(asset_name);
        let part_path = bin_dir.join(format!("{asset_name}.part"));

        crate::logs::push(
            crate::logs::LogLevel::Info,
            "torrserver",
            format!("Downloading {asset_name} ({tag})"),
        );

        let dl_agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(300)))
                .build(),
        );
        let mut dl_res = dl_agent
            .get(&url)
            .header("User-Agent", "nano-tail")
            .call()
            .map_err(|e| format!("Failed to download TorrServer {tag}: {e}"))?;

        let copy_res = (|| -> Result<(), String> {
            let mut file = std::fs::File::create(&part_path)
                .map_err(|e| format!("Failed to create temp file {}: {e}", part_path.display()))?;
            let mut reader = dl_res.body_mut().as_reader();
            std::io::copy(&mut reader, &mut file)
                .map_err(|e| format!("Failed to save TorrServer binary: {e}"))?;
            file.flush()
                .map_err(|e| format!("Failed to flush TorrServer binary: {e}"))?;
            Ok(())
        })();
        if let Err(e) = copy_res {
            let _ = std::fs::remove_file(&part_path);
            return Err(e);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(e) =
                std::fs::set_permissions(&part_path, std::fs::Permissions::from_mode(0o755))
            {
                let _ = std::fs::remove_file(&part_path);
                return Err(format!("Failed to mark TorrServer binary executable: {e}"));
            }
        }

        stop_locked();
        if let Err(e) = std::fs::rename(&part_path, &final_path) {
            let _ = std::fs::remove_file(&part_path);
            return Err(format!("Failed to install TorrServer binary: {e}"));
        }

        crate::logs::push(
            crate::logs::LogLevel::Info,
            "torrserver",
            format!("Installed TorrServer {tag}"),
        );
        Ok(format!("Downloaded TorrServer {tag}"))
    })();

    let mut st = STATE.lock().unwrap();
    st.downloading = false;
    if let Err(ref e) = result {
        st.last_error = Some(e.clone());
    }
    result
}

pub fn ensure_running() -> Result<String, String> {
    ensure_running_inner(true)
}

pub fn start_manual() -> Result<String, String> {
    ensure_running_inner(false)
}

fn ensure_running_inner(require_enabled: bool) -> Result<String, String> {
    let _guard = START_LOCK.lock().unwrap();
    if require_enabled && !enabled() {
        return Err("Built-in TorrServer is disabled".into());
    }
    let port = port();
    if let Some(ver) = probe_echo(port) {
        let mut st = STATE.lock().unwrap();
        st.last_error = None;
        return Ok(format_running(port, &ver));
    }

    reap_or_stop_other_port(port);

    let dir = base_dir()?;
    let bin = match find_binary(&dir) {
        Some(path) => path,
        None => {
            download_latest_locked(&dir)?;
            find_binary(&dir)
                .ok_or_else(|| "TorrServer binary was not found after download".to_string())?
        }
    };
    let db_dir = dir.join("data");
    std::fs::create_dir_all(&db_dir)
        .map_err(|e| format!("Failed to create TorrServer data folder: {e}"))?;

    match spawn_and_wait(&bin, &db_dir, port, Duration::from_secs(10)) {
        Ok(ver) => {
            let mut st = STATE.lock().unwrap();
            st.last_error = None;
            let msg = format_running(port, &ver);
            crate::logs::push(crate::logs::LogLevel::Info, "torrserver", &msg);
            Ok(msg)
        }
        Err(e) => {
            stop_locked();
            let mut st = STATE.lock().unwrap();
            st.last_error = Some(e.clone());
            Err(e)
        }
    }
}

fn spawn_and_wait(
    bin: &Path,
    db_dir: &Path,
    port: u16,
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = Command::new(bin);
    cmd.args(["-p", &port.to_string(), "-i", "127.0.0.1", "-d"])
        .arg(db_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start TorrServer ({}): {e}", bin.display()))?;

    if let Some(stdout) = child.stdout.take() {
        spawn_log_reader(stdout);
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_log_reader(stderr);
    }

    {
        let mut st = STATE.lock().unwrap();
        st.child = Some(child);
        st.child_port = Some(port);
    }

    let step = Duration::from_millis(250);
    let max_tries = (timeout.as_millis() / step.as_millis()).max(1) as usize;
    for _ in 0..max_tries {
        if let Some(ver) = probe_echo(port) {
            return Ok(ver);
        }
        {
            let mut st = STATE.lock().unwrap();
            if let Some(child) = st.child.as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                st.child = None;
                st.child_port = None;
                return Err(format!("TorrServer exited early with status {status}"));
            }
        }
        std::thread::sleep(step);
    }

    Err(format!(
        "Timed out waiting for TorrServer on 127.0.0.1:{port}"
    ))
}

fn spawn_log_reader(stream: impl std::io::Read + Send + 'static) {
    std::thread::spawn(move || {
        let reader = BufReader::new(stream);
        for line in reader.lines().map_while(Result::ok) {
            if !line.trim().is_empty() {
                crate::logs::push(crate::logs::LogLevel::Debug, "torrserver", line);
            }
        }
    });
}

fn reap_or_stop_other_port(target_port: u16) {
    let stale_child = {
        let mut st = STATE.lock().unwrap();
        if let Some(child) = st.child.as_mut()
            && matches!(child.try_wait(), Ok(Some(_)))
        {
            st.child = None;
            st.child_port = None;
            return;
        }
        if st.child.is_some() && st.child_port != Some(target_port) {
            st.child_port = None;
            st.child.take()
        } else {
            None
        }
    };
    if let Some(mut child) = stale_child {
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn stop() -> bool {
    let _guard = START_LOCK.lock().unwrap();
    stop_locked()
}

fn stop_locked() -> bool {
    let child = {
        let mut st = STATE.lock().unwrap();
        st.child_port = None;
        st.child.take()
    };
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
        crate::logs::push(
            crate::logs::LogLevel::Info,
            "torrserver",
            "Stopped built-in TorrServer",
        );
        true
    } else {
        false
    }
}

pub fn handle_service_action(action: &str) {
    if action == "stop" {
        stop();
    } else if let Err(e) = ensure_running() {
        crate::logs::push(
            crate::logs::LogLevel::Error,
            "torrserver",
            format!("auto-start failed: {e}"),
        );
    }
}

pub fn inspect_status() -> Status {
    let port = port();
    let installed = base_dir().ok().and_then(|d| find_binary(&d)).is_some();
    let version = probe_echo(port);
    let mut st = STATE.lock().unwrap();
    if let Some(child) = st.child.as_mut()
        && matches!(child.try_wait(), Ok(Some(_)))
    {
        st.child = None;
        st.child_port = None;
    }
    let managed = st.child.is_some() && st.child_port == Some(port);
    Status {
        running: version.is_some(),
        managed,
        installed,
        downloading: st.downloading,
        port,
        version,
        last_error: st.last_error.clone(),
    }
}

pub fn format_running(port: u16, version: &str) -> String {
    if version.is_empty() {
        format!("Running on 127.0.0.1:{port}")
    } else {
        format!("Running on 127.0.0.1:{port} ({version})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn asset_name_mapping() {
        assert_eq!(
            asset_name_for("linux", "x86_64"),
            Some("TorrServer-linux-amd64")
        );
        assert_eq!(
            asset_name_for("linux", "aarch64"),
            Some("TorrServer-linux-arm64")
        );
        assert_eq!(
            asset_name_for("macos", "x86_64"),
            Some("TorrServer-darwin-amd64")
        );
        assert_eq!(
            asset_name_for("macos", "aarch64"),
            Some("TorrServer-darwin-arm64")
        );
        assert_eq!(
            asset_name_for("windows", "x86_64"),
            Some("TorrServer-windows-amd64.exe")
        );
        assert_eq!(
            asset_name_for("windows", "aarch64"),
            Some("TorrServer-windows-amd64.exe")
        );
        assert_eq!(asset_name_for("freebsd", "x86_64"), None);
    }

    #[test]
    fn parse_release_asset_validates_url() {
        let valid = r#"{
            "tag_name": "MatriX.153",
            "assets": [
                {
                    "name": "TorrServer-linux-amd64",
                    "browser_download_url": "https://github.com/YouROK/TorrServer/releases/download/MatriX.153/TorrServer-linux-amd64"
                }
            ]
        }"#;
        let (tag, url) = parse_release_asset(valid, "TorrServer-linux-amd64").unwrap();
        assert_eq!(tag, "MatriX.153");
        assert!(url.ends_with("/MatriX.153/TorrServer-linux-amd64"));
        assert!(parse_release_asset(valid, "TorrServer-darwin-arm64").is_err());

        let bad_host = r#"{
            "tag_name": "MatriX.153",
            "assets": [
                {
                    "name": "TorrServer-linux-amd64",
                    "browser_download_url": "https://evil.example/TorrServer-linux-amd64"
                }
            ]
        }"#;
        assert!(parse_release_asset(bad_host, "TorrServer-linux-amd64").is_err());
    }

    #[test]
    fn probe_echo_against_mock_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            let body = b"MatriX.153";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
        });

        assert_eq!(probe_echo(port), Some("MatriX.153".into()));
        handle.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn managed_process_spawn_and_stop() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("nano-tail-ts-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db_dir = dir.join("data");
        std::fs::create_dir_all(&db_dir).unwrap();

        let probe_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe_listener.local_addr().unwrap().port();
        drop(probe_listener);

        let script_path = dir.join("mock-torrserver.sh");
        let args_file = dir.join("args.txt");
        let script = format!(
            concat!(
                "#!/usr/bin/env python3\n",
                "import http.server, sys\n",
                "open({:?}, 'w').write('\\n'.join(sys.argv[1:]))\n",
                "args = sys.argv[1:]\n",
                "assert args[0] == '-p' and args[2] == '-i' and args[3] == '127.0.0.1' and args[4] == '-d', args\n",
                "class H(http.server.BaseHTTPRequestHandler):\n",
                "    def log_message(self, *a): pass\n",
                "    def do_GET(self):\n",
                "        if self.path == '/echo':\n",
                "            self.send_response(200); self.send_header('Content-Length', '10'); self.end_headers(); self.wfile.write(b'MatriX.153')\n",
                "        else:\n",
                "            self.send_response(404); self.end_headers()\n",
                "http.server.HTTPServer(('127.0.0.1', int(args[1])), H).serve_forever()\n"
            ),
            args_file.to_string_lossy()
        );
        std::fs::write(&script_path, script).unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();

        let ver = {
            let _guard = START_LOCK.lock().unwrap();
            spawn_and_wait(&script_path, &db_dir, port, Duration::from_secs(5)).unwrap()
        };
        assert_eq!(ver, "MatriX.153");
        let recorded = std::fs::read_to_string(&args_file).unwrap();
        assert!(recorded.contains(&format!("-p\n{port}")));
        assert!(recorded.contains("-i\n127.0.0.1"));
        assert!(recorded.contains(&db_dir.to_string_lossy().to_string()));
        assert!(stop());
        assert_eq!(probe_echo(port), None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
