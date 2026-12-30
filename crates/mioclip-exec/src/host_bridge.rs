//! Generic host action bridge for JS extensions (`clipboard.writeImage`,
//! `paste` with target window focus restore, `triggerActions`, and `notifyUI`).

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use mioclip_core::manifest::PasteShortcut;
use serde_json::Value;

/// Maximum recursion depth allowed for `mioclip.extensions.invoke(...)`.
pub const MAX_EXTENSION_INVOKE_DEPTH: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardImageInfo {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrLine {
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrResult {
    pub text: String,
    pub lines: Vec<OcrLine>,
    pub language: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionCommandInfo {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionSummaryInfo {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub has_actions: bool,
    #[serde(default)]
    pub provides: Vec<String>,
    pub commands: Vec<ExtensionCommandInfo>,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvokeExtensionRequest {
    pub extension_id: String,
    #[serde(default)]
    pub caller_extension_id: Option<String>,
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub payload: Option<serde_json::Value>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub command_id: Option<String>,
    #[serde(default)]
    pub action_id: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub target_hwnd: isize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvokeExtensionResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl InvokeExtensionResult {
    pub fn ok_void() -> Self {
        Self {
            ok: true,
            data: None,
            reason: None,
            error: None,
        }
    }

    pub fn ok_data(data: Option<serde_json::Value>) -> Self {
        Self {
            ok: true,
            data,
            reason: None,
            error: None,
        }
    }

    pub fn err(reason: impl Into<String>, error: Option<String>) -> Self {
        Self {
            ok: false,
            data: None,
            reason: Some(reason.into()),
            error,
        }
    }
}

pub trait HostActionBridge: Send + Sync + 'static {
    fn write_clipboard_image(&self, path: &Path) -> bool;
    fn read_clipboard_image(&self, _dest_dir: &Path) -> Option<ClipboardImageInfo> {
        None
    }
    fn show_notification(&self, _title: &str, _body: &str) -> bool {
        false
    }
    fn focus_and_paste(&self, target_hwnd: isize, shortcut: PasteShortcut) -> bool;
    fn trigger_actions(&self, text: String, target_hwnd: isize) -> bool;
    fn notify_ui(&self, extension_id: &str, payload: Value) -> bool;
    fn capture_screen_region(
        &self,
        _dest_dir: &Path,
    ) -> Result<Option<ClipboardImageInfo>, String> {
        Err("screen capture unavailable".into())
    }
    fn recognize_ocr(
        &self,
        _image_path: &Path,
        _language: Option<&str>,
    ) -> Result<OcrResult, String> {
        Err("OCR unavailable".into())
    }
    fn list_extensions(&self) -> Vec<ExtensionSummaryInfo> {
        Vec::new()
    }
    fn invoke_extension(&self, _req: InvokeExtensionRequest) -> InvokeExtensionResult {
        InvokeExtensionResult::err("unsupported", None)
    }
    fn call_extension(&self, _req: InvokeExtensionRequest) -> InvokeExtensionResult {
        InvokeExtensionResult::err("unsupported", None)
    }
    fn resolve_mirror_urls(&self, url: &str) -> Vec<String> {
        vec![url.to_owned()]
    }
    /// Returns undeclared legacy YAML options (merged across sync, machine-local,
    /// and secret option stores) belonging strictly to `extension_id`, for
    /// idempotent one-time extension data migration.
    fn get_legacy_extension_options(
        &self,
        _extension_id: &str,
    ) -> std::collections::HashMap<String, String> {
        std::collections::HashMap::new()
    }
    /// Clears undeclared legacy YAML options (all when `keys` is `None`, or only
    /// the specified undeclared keys when `Some`) belonging strictly to
    /// `extension_id` and persists the cleanup. Returns the number of distinct
    /// removed keys.
    fn clear_legacy_extension_options(
        &self,
        _extension_id: &str,
        _keys: Option<&[String]>,
    ) -> Result<usize, String> {
        Ok(0)
    }
}

static GLOBAL_BRIDGE: OnceLock<Arc<dyn HostActionBridge>> = OnceLock::new();

thread_local! {
    static SCOPED_BRIDGE: RefCell<Option<Arc<dyn HostActionBridge>>> = const { RefCell::new(None) };
    static ACTIVE_TARGET_HWND: RefCell<isize> = const { RefCell::new(0) };
    static INVOKE_DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Returns the current cross-extension invocation nesting depth on this thread.
pub fn current_invoke_depth() -> u32 {
    INVOKE_DEPTH.with(Cell::get)
}

/// Runs `f` with the cross-extension invocation nesting depth set to `depth`.
pub fn with_invoke_depth<R>(depth: u32, f: impl FnOnce() -> R) -> R {
    struct Guard(u32);
    impl Drop for Guard {
        fn drop(&mut self) {
            INVOKE_DEPTH.with(|slot| slot.set(self.0));
        }
    }
    let prev = INVOKE_DEPTH.with(|slot| slot.replace(depth));
    let _guard = Guard(prev);
    f()
}

/// Registers the process-wide host action bridge.
pub fn register_host_action_bridge(bridge: Arc<dyn HostActionBridge>) {
    let _ = GLOBAL_BRIDGE.set(bridge);
}

/// Overrides the host action bridge on the current thread (used in tests).
pub fn with_host_action_bridge<R>(bridge: Arc<dyn HostActionBridge>, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<Arc<dyn HostActionBridge>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            SCOPED_BRIDGE.with(|slot| {
                *slot.borrow_mut() = self.0.take();
            });
        }
    }
    let prev = SCOPED_BRIDGE.with(|slot| slot.replace(Some(bridge)));
    let _guard = Guard(prev);
    f()
}

/// Returns the thread-scoped override if active, otherwise the registered global bridge.
pub fn current_host_action_bridge() -> Option<Arc<dyn HostActionBridge>> {
    SCOPED_BRIDGE
        .with(|slot| slot.borrow().clone())
        .or_else(|| GLOBAL_BRIDGE.get().cloned())
}

/// Runs `f` with the calling app's target window handle active on this thread.
pub fn with_target_hwnd<R>(target_hwnd: isize, f: impl FnOnce() -> R) -> R {
    struct Guard(isize);
    impl Drop for Guard {
        fn drop(&mut self) {
            ACTIVE_TARGET_HWND.with(|slot| {
                *slot.borrow_mut() = self.0;
            });
        }
    }
    let prev = ACTIVE_TARGET_HWND.with(|slot| slot.replace(target_hwnd));
    let _guard = Guard(prev);
    f()
}

pub(crate) fn current_target_hwnd() -> isize {
    ACTIVE_TARGET_HWND.with(|slot| *slot.borrow())
}
