//! Persistence for movable/resizable floating result panel bounds.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, OnceLock};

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
    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return HashMap::new(),
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "failed to read window positions");
            return HashMap::new();
        }
    };
    let parsed = match serde_json::from_str::<HashMap<String, RememberedWindowBounds>>(&raw) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "window positions file is not valid JSON");
            return HashMap::new();
        }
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
    let bytes = match serde_json::to_vec(map) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "failed to serialize window positions");
            return;
        }
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        tracing::warn!(path = %parent.display(), error = %e, "failed to create window positions directory");
    }
    let tmp = path.with_file_name(format!(".window_positions.tmp-{}", std::process::id()));
    if let Err(e) = std::fs::write(&tmp, &bytes) {
        tracing::warn!(path = %tmp.display(), error = %e, "failed to write temporary window positions file");
        return;
    }
    if let Err(rename_err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        if let Err(e) = std::fs::write(path, &bytes) {
            tracing::warn!(
                path = %path.display(),
                rename_error = %rename_err,
                error = %e,
                "failed to persist window positions"
            );
        }
    }
}

use std::time::{Duration, Instant};

const DEBOUNCE: Duration = Duration::from_millis(300);

struct PendingSave {
    path: PathBuf,
    map: HashMap<String, RememberedWindowBounds>,
    deadline: Instant,
}

struct PosWriter {
    pending: Mutex<Option<PendingSave>>,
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
                    // Coalesce burst drag/resize bounds updates until the latest deadline passes.
                    while let Some(deadline) = guard.as_ref().map(|p| p.deadline) {
                        let now = Instant::now();
                        if now >= deadline {
                            break;
                        }
                        let (next_guard, _) = w
                            .signal
                            .wait_timeout(guard, deadline.saturating_duration_since(now))
                            .unwrap_or_else(|e| e.into_inner());
                        guard = next_guard;
                    }
                    let Some(PendingSave { path, map, .. }) = guard.take() else {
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
    *w.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(PendingSave {
        path,
        map,
        deadline: Instant::now() + DEBOUNCE,
    });
    w.signal.notify_all();
}
