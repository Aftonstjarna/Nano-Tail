//! Single-instance lock and local IPC handoff so relaunching focuses or restores the running app.

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use std::fs::File;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const MAX_HANDOFF_ATTEMPTS: usize = 20;
const HANDOFF_RETRY_DELAY: Duration = Duration::from_millis(100);
const IPC_TIMEOUT: Duration = Duration::from_millis(500);

#[cfg(unix)]
const SOCKET_NAME: &str = "ipc.sock";
#[cfg(unix)]
const MAX_UNIX_SOCKET_BYTES: usize = 100;

#[cfg(windows)]
const PORT_FILE_NAME: &str = "ipc.port";

pub struct InstanceServer {
    pub rx: UnboundedReceiver<()>,
    pub guard: InstanceGuard,
}

pub struct InstanceGuard {
    stop: Arc<AtomicBool>,
    #[cfg(unix)]
    socket_path: Option<PathBuf>,
    #[cfg(windows)]
    port_file: Option<std::path::PathBuf>,
    #[cfg(windows)]
    port: Option<u16>,
    // Keep the advisory lock last so it is released only after the IPC endpoint is removed.
    _lock: File,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(unix)]
        if let Some(path) = self.socket_path.take() {
            let _ = std::os::unix::net::UnixStream::connect(&path);
            let _ = std::fs::remove_file(&path);
        }
        #[cfg(windows)]
        {
            if let Some(port) = self.port.take() {
                let _ = std::net::TcpStream::connect(("127.0.0.1", port));
            }
            if let Some(path) = self.port_file.take() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

pub enum Acquire {
    Primary(InstanceServer),
    HandedOff,
}

pub fn acquire(data_dir: &Path) -> Acquire {
    if let Some(lock) = crate::background::acquire_gui_lock(data_dir) {
        return Acquire::Primary(start_server(data_dir, lock));
    }

    for _ in 0..MAX_HANDOFF_ATTEMPTS {
        if notify_existing(data_dir) {
            return Acquire::HandedOff;
        }
        std::thread::sleep(HANDOFF_RETRY_DELAY);
        if let Some(lock) = crate::background::acquire_gui_lock(data_dir) {
            return Acquire::Primary(start_server(data_dir, lock));
        }
    }

    eprintln!(
        "nano-tail: another instance holds the lock in {}, but did not respond to IPC; exiting",
        data_dir.display()
    );
    Acquire::HandedOff
}

#[cfg(unix)]
fn candidate_socket_paths(data_dir: &Path) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(2);
    let direct = data_dir.join(SOCKET_NAME);
    if direct.as_os_str().len() <= MAX_UNIX_SOCKET_BYTES {
        paths.push(direct);
    }

    let digest = <sha2::Sha256 as sha2::Digest>::digest(data_dir.as_os_str().as_encoded_bytes());
    let file_name = format!(
        "nano-tail-{:02x}{:02x}{:02x}{:02x}.sock",
        digest[0], digest[1], digest[2], digest[3]
    );
    let fallback_dir = fallback_runtime_dir();
    paths.push(fallback_dir.join(file_name));
    paths
}

#[cfg(unix)]
fn fallback_runtime_dir() -> PathBuf {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        let runtime = PathBuf::from(runtime_dir);
        if Path::new("/.flatpak-info").exists() {
            let flatpak_dir = runtime.join("app").join(crate::APP_ID);
            if flatpak_dir.is_dir() {
                return flatpak_dir;
            }
        }
        if runtime.is_dir() {
            return runtime;
        }
    }
    std::env::temp_dir()
}

#[cfg(unix)]
fn start_server(data_dir: &Path, lock: File) -> InstanceServer {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;

    let (tx, rx): (UnboundedSender<()>, UnboundedReceiver<()>) = unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    let mut bound = None;

    for path in candidate_socket_paths(data_dir) {
        let _ = std::fs::remove_file(&path);
        if let Ok(listener) = UnixListener::bind(&path) {
            bound = Some((path, listener));
            break;
        }
    }

    let socket_path = bound.as_ref().map(|(path, _)| path.clone());
    if let Some((_, listener)) = bound {
        let stop_bg = stop.clone();
        std::thread::Builder::new()
            .name("nano-ipc".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut stream) = stream else {
                        continue;
                    };
                    let _ = stream.set_read_timeout(Some(IPC_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));
                    let mut buf = [0u8; 64];
                    if let Ok(n) = stream.read(&mut buf)
                        && buf[..n].trim_ascii() == b"open"
                    {
                        let _ = tx.unbounded_send(());
                        let _ = stream.write_all(b"ok\n");
                        let _ = stream.flush();
                    }
                }
            })
            .ok();
    }

    InstanceServer {
        rx,
        guard: InstanceGuard {
            stop,
            socket_path,
            _lock: lock,
        },
    }
}

#[cfg(unix)]
fn notify_existing(data_dir: &Path) -> bool {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    for path in candidate_socket_paths(data_dir) {
        let Ok(mut stream) = UnixStream::connect(&path) else {
            continue;
        };
        let _ = stream.set_read_timeout(Some(IPC_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));
        if stream.write_all(b"open\n").is_err() || stream.flush().is_err() {
            continue;
        }
        let mut buf = [0u8; 16];
        if let Ok(n) = stream.read(&mut buf)
            && buf[..n].trim_ascii().starts_with(b"ok")
        {
            return true;
        }
    }
    false
}

#[cfg(windows)]
fn start_server(data_dir: &Path, lock: File) -> InstanceServer {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let (tx, rx): (UnboundedSender<()>, UnboundedReceiver<()>) = unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    let mut port_file = None;
    let mut port = None;

    if let Ok(listener) = TcpListener::bind("127.0.0.1:0")
        && let Ok(addr) = listener.local_addr()
    {
        let mut nonce_bytes = [0u8; 16];
        if getrandom::fill(&mut nonce_bytes).is_ok() {
            let mut nonce = String::with_capacity(32);
            for b in nonce_bytes {
                nonce.push_str(&format!("{b:02x}"));
            }
            let path = data_dir.join(PORT_FILE_NAME);
            let tmp = path.with_extension("port.tmp");
            let contents = format!("{} {nonce}\n", addr.port());
            if std::fs::write(&tmp, contents).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                port_file = Some(path);
                port = Some(addr.port());
                let expected = format!("{nonce} open");
                let stop_bg = stop.clone();
                std::thread::Builder::new()
                    .name("nano-ipc".into())
                    .spawn(move || {
                        for stream in listener.incoming() {
                            if stop_bg.load(Ordering::Acquire) {
                                break;
                            }
                            let Ok(mut stream) = stream else {
                                continue;
                            };
                            let _ = stream.set_read_timeout(Some(IPC_TIMEOUT));
                            let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));
                            let mut buf = [0u8; 128];
                            if let Ok(n) = stream.read(&mut buf)
                                && let Ok(msg) = std::str::from_utf8(&buf[..n])
                                && msg.trim() == expected
                            {
                                let _ = tx.unbounded_send(());
                                let _ = stream.write_all(b"ok\n");
                                let _ = stream.flush();
                            }
                        }
                    })
                    .ok();
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }

    InstanceServer {
        rx,
        guard: InstanceGuard {
            stop,
            port_file,
            port,
            _lock: lock,
        },
    }
}

#[cfg(windows)]
fn notify_existing(data_dir: &Path) -> bool {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};

    let Ok(text) = std::fs::read_to_string(data_dir.join(PORT_FILE_NAME)) else {
        return false;
    };
    let mut parts = text.split_whitespace();
    let (Some(port_str), Some(nonce)) = (parts.next(), parts.next()) else {
        return false;
    };
    let Ok(port) = port_str.parse::<u16>() else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, IPC_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(IPC_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));
    let msg = format!("{nonce} open\n");
    if stream.write_all(msg.as_bytes()).is_err() || stream.flush().is_err() {
        return false;
    }
    let mut buf = [0u8; 16];
    matches!(stream.read(&mut buf), Ok(n) if buf[..n].trim_ascii().starts_with(b"ok"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    static NEXT_TEST_DIR: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let id = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("nano-ipc-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn second_instance_hands_off_to_primary_and_triggers_open() {
        let dir = temp_dir("handoff");
        let Acquire::Primary(mut server) = acquire(&dir) else {
            panic!("first acquire should be primary");
        };

        assert!(matches!(acquire(&dir), Acquire::HandedOff));
        assert_eq!(server.rx.try_recv().ok(), Some(()));

        drop(server.guard);
        let Acquire::Primary(server2) = acquire(&dir) else {
            panic!("acquire after releasing guard should be primary");
        };
        drop(server2.guard);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_ipc_file_is_replaced_when_no_primary_holds_lock() {
        let dir = temp_dir("stale");
        #[cfg(unix)]
        std::fs::write(dir.join(SOCKET_NAME), b"stale").unwrap();
        #[cfg(windows)]
        std::fs::write(dir.join(PORT_FILE_NAME), b"1 deadbeef\n").unwrap();

        let Acquire::Primary(server) = acquire(&dir) else {
            panic!("acquire with stale IPC file should succeed as primary");
        };
        drop(server.guard);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn socket_path_falls_back_when_data_dir_is_too_long() {
        let long_dir = PathBuf::from(format!("/tmp/{}", "a".repeat(120)));
        let paths = candidate_socket_paths(&long_dir);
        assert_eq!(paths.len(), 1);
        assert_ne!(paths[0], long_dir.join(SOCKET_NAME));
        assert!(
            paths[0]
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("nano-tail-") && n.ends_with(".sock"))
        );
    }
}
