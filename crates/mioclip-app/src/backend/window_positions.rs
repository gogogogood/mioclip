//! Persistence for movable/resizable floating result panel bounds.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

/// Persisted position and optional size for movable/resizable panel windows.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RememberedWindowBounds {
    pub x: f32,
    pub y: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<f32>,
}

pub(super) const MAX_WINDOW_POSITIONS: usize = 128;

pub(super) fn load_window_positions(
    path: &std::path::Path,
) -> HashMap<String, RememberedWindowBounds> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(parsed) = serde_json::from_str::<HashMap<String, RememberedWindowBounds>>(&raw) else {
        return HashMap::new();
    };
    parsed
        .into_iter()
        .filter(|(k, b)| {
            !k.trim().is_empty()
                && b.x.is_finite()
                && b.y.is_finite()
                && b.w.is_none_or(f32::is_finite)
                && b.h.is_none_or(f32::is_finite)
        })
        .take(MAX_WINDOW_POSITIONS)
        .collect()
}

pub(super) fn save_window_positions(
    path: &std::path::Path,
    map: &HashMap<String, RememberedWindowBounds>,
) {
    let Ok(bytes) = serde_json::to_vec(map) else {
        return;
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_file_name(format!(".window_positions.tmp-{}", std::process::id()));
    if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::write(path, &bytes);
    }
}

struct PosWriter {
    pending: Mutex<Option<(PathBuf, HashMap<String, RememberedWindowBounds>)>>,
    signal: Condvar,
}

fn pos_writer() -> &'static PosWriter {
    static WRITER: OnceLock<PosWriter> = OnceLock::new();
    WRITER.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("mioclip-winpos-writer".into())
            .spawn(|| {
                let w = pos_writer();
                loop {
                    let mut guard = w.pending.lock().unwrap_or_else(|e| e.into_inner());
                    while guard.is_none() {
                        guard = w.signal.wait(guard).unwrap_or_else(|e| e.into_inner());
                    }
                    // Coalesce burst drag/resize bounds updates into a single atomic write.
                    let _ = w.signal.wait_timeout(guard, Duration::from_millis(300));
                    let mut guard = w.pending.lock().unwrap_or_else(|e| e.into_inner());
                    let Some((path, map)) = guard.take() else {
                        continue;
                    };
                    drop(guard);
                    save_window_positions(&path, &map);
                }
            });
        PosWriter {
            pending: Mutex::new(None),
            signal: Condvar::new(),
        }
    })
}

/// Persists `window_positions.json` off the UI thread with 300ms burst coalescing.
pub(super) fn enqueue_save_window_positions(
    path: PathBuf,
    map: HashMap<String, RememberedWindowBounds>,
) {
    if cfg!(test) {
        save_window_positions(&path, &map);
        return;
    }
    let w = pos_writer();
    *w.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some((path, map));
    w.signal.notify_all();
}
