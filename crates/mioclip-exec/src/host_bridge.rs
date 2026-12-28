//! Generic host action bridge for JS extensions (`clipboard.writeImage`,
//! `paste` with target window focus restore, `triggerActions`, and `notifyUI`).

use std::cell::RefCell;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use mioclip_core::manifest::PasteShortcut;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardImageInfo {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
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
}

static GLOBAL_BRIDGE: OnceLock<Arc<dyn HostActionBridge>> = OnceLock::new();

thread_local! {
    static SCOPED_BRIDGE: RefCell<Option<Arc<dyn HostActionBridge>>> = const { RefCell::new(None) };
    static ACTIVE_TARGET_HWND: RefCell<isize> = const { RefCell::new(0) };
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
