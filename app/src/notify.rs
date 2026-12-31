//! Desktop notifications for newly discovered library chapters.

/// Builds `(title, body)` for an update notification, or `None` when nothing new was found.
pub fn format_update_notification(chapters: usize, series: &[String]) -> Option<(String, String)> {
    if chapters == 0 || series.is_empty() {
        return None;
    }
    let title = if chapters == 1 {
        "1 new chapter".to_string()
    } else {
        format!("{chapters} new chapters")
    };
    let body = match series {
        [only] => only.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, c] => format!("{a}, {b}, and {c}"),
        [a, b, rest @ ..] => format!("{a}, {b}, and {} more", rest.len()),
        [] => return None,
    };
    Some((title, body))
}

/// Sends a desktop notification on a background thread so the UI loop never blocks.
pub fn send_updates(chapters: usize, series: Vec<String>) {
    if cfg!(test) {
        return;
    }
    let Some((title, body)) = format_update_notification(chapters, &series) else {
        return;
    };
    std::thread::spawn(move || deliver(&title, &body));
}

/// Sends a desktop notification synchronously for headless background runs.
pub fn send_updates_blocking(chapters: usize, series: &[String]) {
    if cfg!(test) {
        return;
    }
    let Some((title, body)) = format_update_notification(chapters, series) else {
        return;
    };
    deliver(&title, &body);
}

#[cfg(target_os = "linux")]
async fn send_portal(title: &str, body: &str) -> Result<(), ashpd::Error> {
    use ashpd::desktop::notification::{Notification, NotificationProxy};

    let proxy = NotificationProxy::new().await?;
    proxy
        .add_notification("nano-tail-updates", Notification::new(title).body(body))
        .await?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn deliver(title: &str, body: &str) {
    if let Err(portal_err) = futures::executor::block_on(send_portal(title, body)) {
        let fallback = notify_rust::Notification::new()
            .appname("Nano-Tail")
            .summary(title)
            .body(body)
            .icon(crate::APP_ID)
            .show();
        if let Err(dbus_err) = fallback {
            crate::logs::push(
                crate::logs::LogLevel::Warn,
                "notify",
                format!("notification failed (portal: {portal_err}; fallback: {dbus_err})"),
            );
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn deliver(title: &str, body: &str) {
    if let Err(err) = notify_rust::Notification::new()
        .appname("Nano-Tail")
        .summary(title)
        .body(body)
        .show()
    {
        crate::logs::push(
            crate::logs::LogLevel::Warn,
            "notify",
            format!("notification failed: {err}"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::format_update_notification;

    #[test]
    fn formats_update_notification_counts_and_series_lists() {
        assert_eq!(format_update_notification(0, &["A".into()]), None);
        assert_eq!(format_update_notification(3, &[]), None);
        assert_eq!(
            format_update_notification(1, &["Dungeon Meshi".into()]),
            Some(("1 new chapter".into(), "Dungeon Meshi".into()))
        );
        assert_eq!(
            format_update_notification(2, &["A".into(), "B".into()]),
            Some(("2 new chapters".into(), "A and B".into()))
        );
        assert_eq!(
            format_update_notification(4, &["A".into(), "B".into(), "C".into()]),
            Some(("4 new chapters".into(), "A, B, and C".into()))
        );
        assert_eq!(
            format_update_notification(
                9,
                &["A".into(), "B".into(), "C".into(), "D".into(), "E".into()]
            ),
            Some(("9 new chapters".into(), "A, B, and 3 more".into()))
        );
    }
}
