//! In-app ring-buffered log collector with sensitive header/token redaction and crash dump writing.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, Once, OnceLock};

pub const MAX_ENTRIES: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn tag(self) -> &'static str {
        match self {
            LogLevel::Debug => "DBG",
            LogLevel::Info => "INF",
            LogLevel::Warn => "WRN",
            LogLevel::Error => "ERR",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub ts_ms: i64,
    pub level: LogLevel,
    pub source: &'static str,
    pub message: String,
}

static ENTRIES: Mutex<VecDeque<LogEntry>> = Mutex::new(VecDeque::new());
static VERBOSE: AtomicBool = AtomicBool::new(false);
static CRASH_DIR: OnceLock<PathBuf> = OnceLock::new();
static PANIC_HOOK: Once = Once::new();

pub fn set_verbose(on: bool) {
    VERBOSE.store(on, Ordering::Relaxed);
}

pub fn verbose() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

/// Redacts sensitive HTTP headers and auth/clearance token values from log lines.
pub fn redact(input: &str) -> String {
    input
        .lines()
        .map(redact_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn redact_line(line: &str) -> String {
    const HEADER_NAMES: [&str; 6] = [
        "authorization:",
        "proxy-authorization:",
        "cookie:",
        "set-cookie:",
        "x-api-key:",
        "api-key:",
    ];
    let trimmed = line.trim_start();
    let indent_len = line.len() - trimmed.len();
    let lower = trimmed.to_ascii_lowercase();
    for header in HEADER_NAMES {
        if lower.starts_with(header) {
            let prefix = &line[..indent_len + header.len()];
            return format!("{prefix} [REDACTED]");
        }
    }
    let mut out = line.to_string();
    out = redact_token_prefix(&out, "bearer ", true);
    for key in [
        "cf_clearance=",
        "access_token=",
        "refresh_token=",
        "api_key=",
    ] {
        out = redact_token_prefix(&out, key, false);
    }
    out
}

fn redact_token_prefix(input: &str, needle: &str, stop_at_space_only: bool) -> String {
    let lower = input.to_ascii_lowercase();
    let mut result = String::with_capacity(input.len());
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(needle) {
        let start = pos + rel;
        let mut val_start = start + needle.len();
        // Ensure token keys aren't matched mid-identifier.
        let prev_ok = start == 0
            || !input[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        if !prev_ok {
            result.push_str(&input[pos..val_start]);
            pos = val_start;
            continue;
        }
        result.push_str(&input[pos..val_start]);
        if !stop_at_space_only
            && let Some(q) = input[val_start..]
                .chars()
                .next()
                .filter(|c| *c == '"' || *c == '\'')
        {
            result.push(q);
            val_start += q.len_utf8();
        }
        let mut val_end = input.len();
        for (offset, ch) in input[val_start..].char_indices() {
            let boundary = ch.is_whitespace()
                || (!stop_at_space_only && matches!(ch, '&' | ';' | '"' | '\'' | ')'));
            if boundary {
                val_end = val_start + offset;
                break;
            }
        }
        if val_end > val_start {
            result.push_str("[REDACTED]");
            pos = val_end;
        } else {
            pos = val_start;
        }
    }
    result.push_str(&input[pos..]);
    result
}

pub fn push(level: LogLevel, source: &'static str, message: impl AsRef<str>) {
    if level == LogLevel::Debug && !verbose() {
        return;
    }
    let cleaned = message.as_ref().trim_end_matches(['\r', '\n']);
    if cleaned.trim().is_empty() {
        return;
    }
    let entry = LogEntry {
        ts_ms: crate::store::now_ms(),
        level,
        source,
        message: redact(cleaned),
    };
    let Ok(mut entries) = ENTRIES.lock() else {
        return;
    };
    push_bounded(&mut entries, entry, MAX_ENTRIES);
}

fn push_bounded(entries: &mut VecDeque<LogEntry>, entry: LogEntry, cap: usize) {
    if entries.len() >= cap {
        let overflow = entries.len() + 1 - cap;
        entries.drain(..overflow);
    }
    entries.push_back(entry);
}

pub fn snapshot() -> Vec<LogEntry> {
    ENTRIES
        .lock()
        .map(|e| e.iter().cloned().collect())
        .unwrap_or_default()
}

pub fn clear() {
    if let Ok(mut entries) = ENTRIES.lock() {
        entries.clear();
    }
}

pub fn format_time(ts_ms: i64) -> String {
    let total_secs = ts_ms.div_euclid(1000).rem_euclid(86_400);
    let h = total_secs / 3600;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn format_dump() -> String {
    let entries = snapshot();
    let mut out = format!(
        "Nano-Tail {} ({}/{}) verbose={} exported_ms={}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        verbose(),
        crate::store::now_ms()
    );
    out.push_str("------------------------------------------------------------\n");
    for e in entries {
        out.push_str(&format!(
            "[{}] [{}] [{}] {}\n",
            format_time(e.ts_ms),
            e.level.tag(),
            e.source,
            e.message
        ));
    }
    out
}

pub fn install_panic_hook(data_dir: PathBuf) {
    let _ = CRASH_DIR.set(data_dir);
    PANIC_HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "panic".to_string()
            };
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".into());
            let msg = format!("Panic at {loc}: {payload}");
            push(LogLevel::Error, "panic", &msg);
            if let Some(dir) = CRASH_DIR.get() {
                let path = dir.join("crash.log");
                let content = format!("{msg}\n\n{}", format_dump());
                let _ = std::fs::write(path, content);
            }
            prev(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_sensitive_headers_and_tokens() {
        assert_eq!(
            redact("Authorization: Bearer secret-token-123"),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            redact("cookie: session=abc; cf_clearance=xyz"),
            "cookie: [REDACTED]"
        );
        assert_eq!(
            redact("Set-Cookie: sid=999; HttpOnly"),
            "Set-Cookie: [REDACTED]"
        );
        assert_eq!(redact("X-Api-Key: mykey"), "X-Api-Key: [REDACTED]");
        assert_eq!(
            redact("GET https://example.com/?access_token=tok1&page=1 cf_clearance=abc123;"),
            "GET https://example.com/?access_token=[REDACTED]&page=1 cf_clearance=[REDACTED];"
        );
        assert_eq!(
            redact("Header had bearer mySecretJwtToken and refresh_token=\"ref123\""),
            "Header had bearer [REDACTED] and refresh_token=\"[REDACTED]\""
        );
        assert_eq!(
            redact("[http] GET example.com/manga -> 200 (15ms)"),
            "[http] GET example.com/manga -> 200 (15ms)"
        );
    }

    #[test]
    fn ring_buffer_caps_and_verbose_filters_debug() {
        let mut q = VecDeque::new();
        for i in 0..5 {
            push_bounded(
                &mut q,
                LogEntry {
                    ts_ms: i,
                    level: LogLevel::Info,
                    source: "t",
                    message: format!("m{i}"),
                },
                3,
            );
        }
        assert_eq!(q.len(), 3);
        assert_eq!(q.front().unwrap().message, "m2");
        assert_eq!(q.back().unwrap().message, "m4");

        clear();
        set_verbose(false);
        push(LogLevel::Debug, "test", "hidden debug line");
        push(LogLevel::Info, "test", "visible info line");
        assert!(!snapshot().iter().any(|e| e.message == "hidden debug line"));
        assert!(snapshot().iter().any(|e| e.message == "visible info line"));

        set_verbose(true);
        push(LogLevel::Debug, "test", "shown debug line");
        assert!(snapshot().iter().any(|e| e.message == "shown debug line"));
        set_verbose(false);
        clear();
    }
}
