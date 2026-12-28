//! Cross-platform, non-blocking OS system notifications for JS extensions (`mioclip.notify`).
//!
//! Includes a lightweight sliding-window rate limiter (max 5 notifications per 5s)
//! so a runaway script cannot flood the OS notification center.

use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const RATE_WINDOW: Duration = Duration::from_secs(5);
const MAX_BURST: usize = 5;

static NOTIFY_TIMESTAMPS: LazyLock<Mutex<VecDeque<Instant>>> =
    LazyLock::new(|| Mutex::new(VecDeque::with_capacity(MAX_BURST)));

fn allow_notification_at(queue: &mut VecDeque<Instant>, now: Instant) -> bool {
    while let Some(&front) = queue.front() {
        if now.duration_since(front) >= RATE_WINDOW {
            queue.pop_front();
        } else {
            break;
        }
    }
    if queue.len() >= MAX_BURST {
        return false;
    }
    queue.push_back(now);
    true
}

#[cfg(any(windows, test))]
pub(crate) fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(windows)]
fn ensure_windows_aumid_registered() {
    static AUMID_ONCE: std::sync::Once = std::sync::Once::new();
    AUMID_ONCE.call_once(|| {
        use windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
            RegCreateKeyExW, RegSetValueExW,
        };
        use windows::core::w;

        let mut key = HKEY::default();
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                w!(r"Software\Classes\AppUserModelId\com.unifan.mioclip"),
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut key,
                None,
            )
        };
        if status.is_err() {
            tracing::debug!(error = ?status, "failed to open/create HKCU AppUserModelId key");
            return;
        }
        let wide: Vec<u16> = "MioClip".encode_utf16().chain(std::iter::once(0)).collect();
        let bytes =
            unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
        let set_status =
            unsafe { RegSetValueExW(key, w!("DisplayName"), Some(0), REG_SZ, Some(bytes)) };
        if set_status.is_err() {
            tracing::debug!(error = ?set_status, "failed to set AUMID DisplayName");
        }
        unsafe {
            let _ = RegCloseKey(key);
        }
    });
}

#[cfg(windows)]
fn dispatch_native_notification(title: &str, body: &str) {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::core::HSTRING;

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com = ComGuard(hr.is_ok());

    ensure_windows_aumid_registered();

    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        escape_xml(title),
        escape_xml(body)
    );
    let doc = match XmlDocument::new() {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!(error = %e, "failed to create toast XmlDocument");
            return;
        }
    };
    if let Err(e) = doc.LoadXml(&HSTRING::from(xml)) {
        tracing::warn!(error = %e, "failed to parse toast XML");
        return;
    }
    let toast = match ToastNotification::CreateToastNotification(&doc) {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(error = %e, "failed to create ToastNotification");
            return;
        }
    };
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from("com.unifan.mioclip"))
            .or_else(|_| ToastNotificationManager::CreateToastNotifier());
    match notifier {
        Ok(n) => {
            if let Err(e) = n.Show(&toast) {
                tracing::warn!(error = %e, "failed to show Windows toast notification");
            } else {
                tracing::info!("dispatched Windows toast notification");
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "failed to acquire Windows toast notifier");
        }
    }
}

#[cfg(target_os = "macos")]
fn dispatch_native_notification(title: &str, body: &str) {
    let status = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv\n  display notification (item 2 of argv) with title (item 1 of argv)\nend run",
            "--",
            title,
            body,
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if let Err(e) = status {
        tracing::warn!(error = %e, "failed to run osascript for macOS notification");
    }
}

#[cfg(target_os = "linux")]
fn dispatch_native_notification(title: &str, body: &str) {
    let status = std::process::Command::new("notify-send")
        .args(["--app-name=MioClip", "--", title, body])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    if let Err(e) = status {
        tracing::warn!(error = %e, "failed to run notify-send for Linux notification");
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn dispatch_native_notification(_title: &str, _body: &str) {}

/// Rate-limits and dispatches a native OS notification on a detached helper thread.
/// Returns `true` if accepted for display, or `false` if throttled/failed to spawn.
pub(crate) fn show_system_notification(title: &str, body: &str) -> bool {
    let allowed = {
        let mut q = NOTIFY_TIMESTAMPS.lock().unwrap_or_else(|e| e.into_inner());
        allow_notification_at(&mut q, Instant::now())
    };
    if !allowed {
        tracing::debug!("dropped OS notification due to burst rate limit");
        return false;
    }
    let t = title.to_owned();
    let b = body.to_owned();
    std::thread::Builder::new()
        .name("mioclip-os-notify".into())
        .spawn(move || {
            dispatch_native_notification(&t, &b);
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_xml_handles_all_special_chars() {
        assert_eq!(
            escape_xml(r#"A & B <tag attr="1">'ok'</tag>"#),
            "A &amp; B &lt;tag attr=&quot;1&quot;&gt;&apos;ok&apos;&lt;/tag&gt;"
        );
    }

    #[test]
    fn rate_limiter_blocks_burst_and_recovers_after_window() {
        let mut q = VecDeque::new();
        let start = Instant::now();
        for i in 0..MAX_BURST {
            assert!(allow_notification_at(
                &mut q,
                start + Duration::from_millis(i as u64 * 100)
            ));
        }
        assert!(!allow_notification_at(
            &mut q,
            start + Duration::from_secs(1)
        ));
        assert!(allow_notification_at(
            &mut q,
            start + RATE_WINDOW + Duration::from_millis(1)
        ));
    }
}
