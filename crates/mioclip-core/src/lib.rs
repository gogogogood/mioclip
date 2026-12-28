pub mod clipboard_monitor;
pub mod detect;
pub mod diag_log;
pub mod hook;
pub mod html;
pub mod manifest;
pub mod rules;
pub mod secret;
pub mod tld;
pub mod types;

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;

#[cfg(windows)]
pub mod capture;
#[cfg(target_os = "macos")]
#[path = "macos/capture.rs"]
pub mod capture;
#[cfg(target_os = "linux")]
#[path = "linux/capture.rs"]
pub mod capture;

#[cfg(windows)]
pub mod win;
#[cfg(target_os = "macos")]
#[path = "macos/win.rs"]
pub mod win;
#[cfg(target_os = "linux")]
#[path = "linux/win.rs"]
pub mod win;

pub use html::html_to_markdown;
pub use rules::{
    AppCaptureMode, AppRule, ToolsBarRule, ToolsBarRulePolicy, contains_ignore_case,
    is_browser_page_excluded, is_url_excluded, match_app_rule, match_tools_bar_rule,
    matches_excluded_app,
};
pub mod tools_trigger;
pub use types::{Anchor, CaptureMethod, Place, Point, PosLevel, Rect, Selection};

static TUTORIAL_ALLOW_OWN_WINDOW: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Temporarily allow MioClip's own window (the interactive onboarding wizard) to participate
/// in selection and long-press capture without mutating user rules or settings.
pub fn set_tutorial_allow_own_window(allow: bool) {
    TUTORIAL_ALLOW_OWN_WINDOW.store(allow, std::sync::atomic::Ordering::Release);
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    hook::MouseHook::wake();
}

/// Whether MioClip's own window is temporarily permitted to trigger capture during onboarding.
pub fn tutorial_allow_own_window() -> bool {
    TUTORIAL_ALLOW_OWN_WINDOW.load(std::sync::atomic::Ordering::Acquire)
}

/// Read the current clipboard plain text without simulating copy or mutating the clipboard.
pub fn read_clipboard_text() -> Option<String> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        capture::clipboard::read_text()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

/// Read the current clipboard HTML fragment without simulating copy or mutating the clipboard.
pub fn read_clipboard_html() -> Option<String> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        capture::clipboard::read_html()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub use capture::{Engine, fetch_deferred_selection_with_shortcut};
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub use hook::MouseHook;
pub use hook::gesture::{
    Event, GestureDetector, MouseEventKind, RawMouseEvent, Trigger, TriggerKind,
};

pub(crate) fn normalize_locale_tag(raw: &str) -> Option<String> {
    let stripped = raw
        .trim()
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .trim();
    if stripped.is_empty() {
        return None;
    }
    let normalized = stripped.replace('_', "-").to_ascii_lowercase();
    if matches!(normalized.as_str(), "c" | "posix") {
        return None;
    }
    Some(normalized)
}

#[cfg(windows)]
pub fn system_language() -> String {
    let mut buf = [0u16; 85];
    let len = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut buf) };
    if len > 1 {
        let end = (len as usize).saturating_sub(1).min(buf.len());
        let raw = String::from_utf16_lossy(&buf[..end]);
        if let Some(tag) = normalize_locale_tag(&raw) {
            return tag;
        }
    }
    let lang_id = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    match lang_id & 0x00FF {
        0x04 => "zh".to_owned(),
        0x07 => "de".to_owned(),
        0x09 => "en".to_owned(),
        _ => "en".to_owned(),
    }
}

#[cfg(target_os = "macos")]
pub fn system_language() -> String {
    macos::ffi::preferred_language()
        .as_deref()
        .and_then(normalize_locale_tag)
        .unwrap_or_else(|| "en".to_owned())
}

#[cfg(all(not(windows), not(target_os = "macos")))]
pub fn system_language() -> String {
    for key in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                continue;
            }
            if key == "LANGUAGE" {
                for entry in trimmed.split(':') {
                    if let Some(tag) = normalize_locale_tag(entry) {
                        return tag;
                    }
                }
                continue;
            }
            if let Some(tag) = normalize_locale_tag(trimmed) {
                return tag;
            }
        }
    }
    "en".to_owned()
}

pub fn system_is_chinese() -> bool {
    system_language().starts_with("zh")
}

#[cfg(windows)]
pub fn system_is_dark() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut data: u32 = 1;
    let mut size: u32 = 4;
    let res = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    if res.is_ok() { data == 0 } else { true }
}

#[cfg(target_os = "macos")]
pub fn system_is_dark() -> bool {
    macos::ffi::apple_interface_is_dark()
}

#[cfg(target_os = "linux")]
pub fn system_is_dark() -> bool {
    win::system_is_dark()
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn system_is_dark() -> bool {
    true
}

#[cfg(test)]
mod locale_tests {
    use super::normalize_locale_tag;

    #[test]
    fn normalizes_locale_tags_and_skips_posix_defaults() {
        assert_eq!(
            normalize_locale_tag("zh_CN.UTF-8").as_deref(),
            Some("zh-cn")
        );
        assert_eq!(
            normalize_locale_tag("de_DE@calendar=gregorian").as_deref(),
            Some("de-de")
        );
        assert_eq!(normalize_locale_tag(" DE-CH ").as_deref(), Some("de-ch"));
        assert_eq!(normalize_locale_tag("C"), None);
        assert_eq!(normalize_locale_tag("POSIX"), None);
        assert_eq!(normalize_locale_tag("  "), None);
    }
}
