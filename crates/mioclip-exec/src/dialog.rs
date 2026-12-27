//! Cross-platform asynchronous file/folder dialog bridge for JS extensions (`mioclip.dialog`).
//!
//! Host applications register a main-thread handler via [`set_file_dialog_handler`].
//! A single-flight guard prevents stacked OS modal dialogs and uses an RAII completion
//! wrapper so cancelled or dropped callbacks never leave the guard stuck.

use std::path::Path;
use std::sync::{
    Arc, RwLock,
    atomic::{AtomicBool, Ordering},
};

use serde::{Deserialize, Serialize};

const MAX_TEXT_CHARS: usize = 128;
const MAX_DIR_CHARS: usize = 1024;
const MAX_FILTERS: usize = 16;
const MAX_EXTENSIONS_PER_FILTER: usize = 32;
const MAX_EXTENSION_LEN: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileDialogKind {
    OpenFile,
    OpenFolder,
    SaveFile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DialogFileFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDialogRequest {
    pub kind: FileDialogKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(default)]
    pub filters: Vec<DialogFileFilter>,
    #[serde(default)]
    pub multiple: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDialogResponse {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl FileDialogResponse {
    pub fn ok(paths: Vec<String>) -> Self {
        Self { paths, error: None }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            paths: Vec::new(),
            error: Some(msg.into()),
        }
    }
}

pub type FileDialogDone = Box<dyn FnOnce(FileDialogResponse) + Send>;
pub type FileDialogHandler = Arc<dyn Fn(FileDialogRequest, FileDialogDone) + Send + Sync>;

static GLOBAL_HANDLER: RwLock<Option<FileDialogHandler>> = RwLock::new(None);
static DIALOG_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

thread_local! {
    static LOCAL_HANDLER: std::cell::RefCell<Option<(FileDialogHandler, Arc<AtomicBool>)>> =
        const { std::cell::RefCell::new(None) };
}

/// Registers the process-wide main-thread file dialog handler.
pub fn set_file_dialog_handler(handler: FileDialogHandler) {
    if let Ok(mut slot) = GLOBAL_HANDLER.write() {
        *slot = Some(handler);
    }
}

/// Clears the process-wide file dialog handler.
pub fn clear_file_dialog_handler() {
    if let Ok(mut slot) = GLOBAL_HANDLER.write() {
        *slot = None;
    }
}

/// Returns `true` when the global OS file dialog is currently open.
pub fn is_file_dialog_open() -> bool {
    DIALOG_IN_FLIGHT.load(Ordering::Acquire)
}

/// Runs `f` with a thread-local file dialog handler override (for isolated tests).
pub fn with_file_dialog_handler<R>(handler: FileDialogHandler, f: impl FnOnce() -> R) -> R {
    struct Guard(Option<(FileDialogHandler, Arc<AtomicBool>)>);
    impl Drop for Guard {
        fn drop(&mut self) {
            LOCAL_HANDLER.with(|slot| {
                *slot.borrow_mut() = self.0.take();
            });
        }
    }
    let scope_flag = Arc::new(AtomicBool::new(false));
    let prev = LOCAL_HANDLER.with(|slot| slot.replace(Some((handler, scope_flag))));
    let _guard = Guard(prev);
    f()
}

struct FlightRelease {
    flag: Option<Arc<AtomicBool>>,
    global: bool,
}

impl FlightRelease {
    fn new_global() -> Self {
        Self {
            flag: None,
            global: true,
        }
    }

    fn new_local(flag: Arc<AtomicBool>) -> Self {
        Self {
            flag: Some(flag),
            global: false,
        }
    }

    fn release(&mut self) {
        if self.global {
            self.global = false;
            DIALOG_IN_FLIGHT.store(false, Ordering::Release);
        } else if let Some(flag) = self.flag.take() {
            flag.store(false, Ordering::Release);
        }
    }
}

impl Drop for FlightRelease {
    fn drop(&mut self) {
        self.release();
    }
}

/// Dispatches `req` to the active file dialog handler with single-flight protection.
/// Guarantees `done` is called at most once; if no handler is registered or another
/// dialog is already open, responds immediately with an error.
pub fn invoke_file_dialog(req: FileDialogRequest, done: FileDialogDone) {
    let local = LOCAL_HANDLER.with(|slot| slot.borrow().clone());
    if let Some((handler, scope_flag)) = local {
        if scope_flag
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            done(FileDialogResponse::err(
                "Another file dialog is already open",
            ));
            return;
        }
        let mut guard = FlightRelease::new_local(scope_flag);
        let wrapped: FileDialogDone = Box::new(move |resp| {
            guard.release();
            done(resp);
        });
        handler(req, wrapped);
        return;
    }

    let global = GLOBAL_HANDLER.read().ok().and_then(|slot| slot.clone());
    let Some(handler) = global else {
        done(FileDialogResponse::err(
            "File dialog is unavailable in this environment",
        ));
        return;
    };
    if DIALOG_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        done(FileDialogResponse::err(
            "Another file dialog is already open",
        ));
        return;
    }
    let mut guard = FlightRelease::new_global();
    let wrapped: FileDialogDone = Box::new(move |resp| {
        guard.release();
        done(resp);
    });
    handler(req, wrapped);
}

fn sanitize_label(raw: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn sanitize_file_name(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .take(MAX_TEXT_CHARS)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty() && trimmed != "." && trimmed != "..").then(|| trimmed.to_owned())
}

fn sanitize_directory(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let bounded: String = trimmed.chars().take(MAX_DIR_CHARS).collect();
    let expanded = mioclip_ext::detect::expand_path(&bounded);
    let path = Path::new(&expanded);
    path.is_dir().then(|| path.to_string_lossy().into_owned())
}

fn sanitize_extension(raw: &str) -> Option<String> {
    let ext = raw
        .trim()
        .trim_start_matches('*')
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if ext.is_empty() || ext.len() > MAX_EXTENSION_LEN {
        return None;
    }
    let bytes = ext.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
        return None;
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(ext)
}

fn sanitize_filter_extensions(items: &[serde_json::Value]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let Some(raw) = item.as_str() else {
            continue;
        };
        if let Some(ext) = sanitize_extension(raw)
            && !out.contains(&ext)
        {
            out.push(ext);
            if out.len() >= MAX_EXTENSIONS_PER_FILTER {
                break;
            }
        }
    }
    out
}

fn parse_filters(val: Option<&serde_json::Value>) -> Vec<DialogFileFilter> {
    let Some(arr) = val.and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    if arr.is_empty() {
        return Vec::new();
    }
    // Shorthand: `filters: ["png", "jpg"]`
    if arr.iter().all(serde_json::Value::is_string) {
        let extensions = sanitize_filter_extensions(arr);
        return if extensions.is_empty() {
            Vec::new()
        } else {
            vec![DialogFileFilter {
                name: "Files".to_owned(),
                extensions,
            }]
        };
    }

    let mut out = Vec::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(ext_arr) = obj.get("extensions").and_then(serde_json::Value::as_array) else {
            continue;
        };
        let extensions = sanitize_filter_extensions(ext_arr);
        if extensions.is_empty() {
            continue;
        }
        let name = obj
            .get("name")
            .and_then(serde_json::Value::as_str)
            .and_then(|s| sanitize_label(s, MAX_TEXT_CHARS))
            .unwrap_or_else(|| "Files".to_owned());
        out.push(DialogFileFilter { name, extensions });
        if out.len() >= MAX_FILTERS {
            break;
        }
    }
    out
}

/// Parses and sanitizes JS options JSON for a file/folder dialog request.
pub fn parse_dialog_request(kind: FileDialogKind, opts_json: &str) -> FileDialogRequest {
    let parsed: serde_json::Value = serde_json::from_str(opts_json).unwrap_or_default();
    let obj = parsed.as_object();

    let title = obj
        .and_then(|m| m.get("title"))
        .and_then(serde_json::Value::as_str)
        .and_then(|s| sanitize_label(s, MAX_TEXT_CHARS));
    let button_label = obj
        .and_then(|m| m.get("buttonLabel"))
        .and_then(serde_json::Value::as_str)
        .and_then(|s| sanitize_label(s, MAX_TEXT_CHARS));
    let directory = obj
        .and_then(|m| m.get("defaultPath").or_else(|| m.get("directory")))
        .and_then(serde_json::Value::as_str)
        .and_then(sanitize_directory);
    let file_name = if kind == FileDialogKind::SaveFile {
        obj.and_then(|m| m.get("defaultName").or_else(|| m.get("fileName")))
            .and_then(serde_json::Value::as_str)
            .and_then(sanitize_file_name)
    } else {
        None
    };
    let multiple = kind != FileDialogKind::SaveFile
        && obj
            .and_then(|m| m.get("multiple"))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
    let filters = if kind == FileDialogKind::OpenFolder {
        Vec::new()
    } else {
        parse_filters(obj.and_then(|m| m.get("filters")))
    };

    FileDialogRequest {
        kind,
        title,
        button_label,
        directory,
        file_name,
        filters,
        multiple,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn parse_dialog_request_sanitizes_filters_filename_and_directory() {
        let dir = std::env::temp_dir();
        let req = parse_dialog_request(
            FileDialogKind::SaveFile,
            &serde_json::json!({
                "title": "  Export\nReport  ",
                "buttonLabel": "Save\tNow",
                "defaultName": "dir/sub\\out.md",
                "defaultPath": dir.to_string_lossy(),
                "multiple": true,
                "filters": [
                    { "name": "Markdown", "extensions": [".MD", "*.markdown", "bad ext!", "tar.gz", "md", "../x"] },
                    { "name": "Empty", "extensions": ["***", ""] }
                ]
            })
            .to_string(),
        );
        assert_eq!(req.title.as_deref(), Some("ExportReport"));
        assert_eq!(req.button_label.as_deref(), Some("SaveNow"));
        assert_eq!(req.file_name.as_deref(), Some("dirsubout.md"));
        assert!(req.directory.is_some());
        assert!(!req.multiple, "saveFile must never allow multiple");
        assert_eq!(req.filters.len(), 1);
        assert_eq!(req.filters[0].name, "Markdown");
        assert_eq!(req.filters[0].extensions, vec!["md", "markdown", "tar.gz"]);

        // Shorthand string filter array & nonexistent directory ignored.
        let open_req = parse_dialog_request(
            FileDialogKind::OpenFile,
            r#"{"filters":["*.PNG","jpg","bad;ext"],"defaultPath":"/definitely/not/a/dir/mioclip"}"#,
        );
        assert_eq!(open_req.directory, None);
        assert_eq!(open_req.filters.len(), 1);
        assert_eq!(open_req.filters[0].name, "Files");
        assert_eq!(open_req.filters[0].extensions, vec!["png", "jpg"]);

        // Folder dialogs always strip filters.
        let folder_req = parse_dialog_request(
            FileDialogKind::OpenFolder,
            r#"{"filters":["png"],"defaultName":"ignored.txt","multiple":true}"#,
        );
        assert!(folder_req.filters.is_empty());
        assert_eq!(folder_req.file_name, None);
        assert!(folder_req.multiple);
    }

    #[test]
    fn single_flight_rejects_concurrent_and_releases_on_drop() {
        let held_done: Arc<Mutex<Option<FileDialogDone>>> = Arc::new(Mutex::new(None));
        let held_clone = Arc::clone(&held_done);
        let handler: FileDialogHandler = Arc::new(move |_req, done| {
            *held_clone.lock().unwrap() = Some(done);
        });

        with_file_dialog_handler(handler, || {
            let req = FileDialogRequest {
                kind: FileDialogKind::OpenFile,
                title: None,
                button_label: None,
                directory: None,
                file_name: None,
                filters: Vec::new(),
                multiple: false,
            };
            invoke_file_dialog(req.clone(), Box::new(|_| {}));

            let err = Arc::new(Mutex::new(None::<String>));
            let err_c = Arc::clone(&err);
            invoke_file_dialog(
                req.clone(),
                Box::new(move |resp| *err_c.lock().unwrap() = resp.error),
            );
            assert!(
                err.lock()
                    .unwrap()
                    .as_deref()
                    .is_some_and(|m| m.contains("already open"))
            );

            // Dropping the held callback without calling it must release the lock.
            drop(held_done.lock().unwrap().take());

            let err2 = Arc::new(Mutex::new(None::<String>));
            let err2_c = Arc::clone(&err2);
            invoke_file_dialog(
                req,
                Box::new(move |resp| *err2_c.lock().unwrap() = resp.error),
            );
            assert!(err2.lock().unwrap().is_none());
            drop(held_done.lock().unwrap().take());
        });
    }
}
