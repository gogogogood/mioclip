//! Pluggable OS event producers wired into the generic stateful `ExtensionEventHost`.
//!
//! Contains zero domain-specific storage/business logic: producers start only when at
//! least one enabled, entitled extension subscribes to their event name and shut down
//! automatically when the subscriber count drops to zero.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use image::{DynamicImage, ImageEncoder as _, RgbaImage};
use mioclip_core::clipboard_monitor::{ClipboardCaptured, ClipboardMonitor};
use mioclip_exec::{EventExtSpec, ExtensionEvent, ExtensionEventHost};
use mioclip_ext::registry::ExtensionEntry;
use mioclip_runtime::{catalog, settings::Settings};
use sha2::{Digest as _, Sha256};

const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
const THUMB_MAX_W: u32 = 240;
const THUMB_MAX_H: u32 = 180;

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn hex_digest(prefix: &[u8], payload: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(prefix);
    hasher.update(payload);
    let out = hasher.finalize();
    let mut hex = String::with_capacity(out.len() * 2);
    for b in out {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn encode_png_rgba(img: &DynamicImage) -> Option<Vec<u8>> {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut buf = Vec::new();
    image::codecs::png::PngEncoder::new(&mut buf)
        .write_image(rgba.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(buf)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> bool {
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, bytes).is_err() {
        return false;
    }
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    true
}

struct ClipboardProducerState {
    monitor: Option<ClipboardMonitor>,
    subscribers: Vec<(String, PathBuf)>,
    tx: OnceLock<mpsc::SyncSender<()>>,
}

static CLIPBOARD_PRODUCER: LazyLock<Mutex<ClipboardProducerState>> = LazyLock::new(|| {
    Mutex::new(ClipboardProducerState {
        monitor: None,
        subscribers: Vec::new(),
        tx: OnceLock::new(),
    })
});

fn decode_captured_image(
    png_bytes: Option<Vec<u8>>,
    rgba: Option<(Vec<u8>, u32, u32)>,
) -> Option<(DynamicImage, Vec<u8>)> {
    let (img, png): (DynamicImage, Vec<u8>) = if let Some(bytes) = png_bytes {
        if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
            return None;
        }
        let decoded = image::load_from_memory(&bytes).ok()?;
        (decoded, bytes)
    } else if let Some((raw, w, h)) = rgba {
        let buf = RgbaImage::from_raw(w, h, raw)?;
        let decoded = DynamicImage::ImageRgba8(buf);
        let encoded = encode_png_rgba(&decoded)?;
        if encoded.len() > MAX_IMAGE_BYTES {
            return None;
        }
        (decoded, encoded)
    } else {
        return None;
    };
    let (w, h) = (img.width(), img.height());
    if w == 0
        || h == 0
        || w > mioclip_core::clipboard_monitor::MAX_HISTORY_IMAGE_DIM
        || h > mioclip_core::clipboard_monitor::MAX_HISTORY_IMAGE_DIM
    {
        return None;
    }
    Some((img, png))
}

/// Captures the current clipboard image (if any) as a deduplicated PNG file inside `dest_dir`.
/// Returns `None` if the clipboard does not hold an image or exceeds size/dimension caps.
pub(crate) fn save_clipboard_image_to_dir(
    dest_dir: &Path,
) -> Option<mioclip_exec::ClipboardImageInfo> {
    let ClipboardCaptured::Image {
        png_bytes, rgba, ..
    } = mioclip_core::clipboard_monitor::read_clipboard_for_history(true)?
    else {
        return None;
    };
    let (img, png) = decode_captured_image(png_bytes, rgba)?;
    let hash = hex_digest(b"I:", &png);
    let img_path = dest_dir.join(format!("clip_{hash}.png"));
    if !img_path.is_file() && !write_atomic(&img_path, &png) {
        return None;
    }
    Some(mioclip_exec::ClipboardImageInfo {
        path: img_path.to_string_lossy().into_owned(),
        width: img.width(),
        height: img.height(),
        bytes: png.len() as u64,
    })
}

fn dispatch_clipboard_capture() {
    let subs = CLIPBOARD_PRODUCER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .subscribers
        .clone();
    if subs.is_empty() {
        return;
    }
    let Some(captured) = mioclip_core::clipboard_monitor::read_clipboard_for_history(true) else {
        return;
    };
    let timestamp = now_millis();
    match captured {
        ClipboardCaptured::Text { text, source_app } => {
            if text.trim().is_empty() {
                return;
            }
            let hash = hex_digest(b"T:", text.as_bytes());
            let char_count = text.chars().count();
            EVENT_HOST.dispatch_event(ExtensionEvent {
                event_type: "clipboard.change".to_owned(),
                payload: serde_json::json!({
                    "kind": "text",
                    "text": text,
                    "hash": hash,
                    "charCount": char_count,
                    "sourceApp": source_app,
                    "timestamp": timestamp,
                }),
                target_extension_id: None,
            });
        }
        ClipboardCaptured::Image {
            png_bytes,
            rgba,
            source_app,
        } => {
            let Some((img, png)) = decode_captured_image(png_bytes, rgba) else {
                return;
            };
            let width = img.width();
            let height = img.height();
            let hash = hex_digest(b"I:", &png);
            let thumb_png = encode_png_rgba(&img.thumbnail(THUMB_MAX_W, THUMB_MAX_H));
            for (ext_id, ext_data_dir) in subs {
                let dir = ext_data_dir.join("clipboard");
                let img_path = dir.join(format!("{hash}.png"));
                if !img_path.is_file() && !write_atomic(&img_path, &png) {
                    continue;
                }
                let thumb_path = dir.join(format!("{hash}_thumb.png"));
                if !thumb_path.is_file()
                    && let Some(ref tp) = thumb_png
                {
                    let _ = write_atomic(&thumb_path, tp);
                }
                EVENT_HOST.dispatch_event(ExtensionEvent {
                    event_type: "clipboard.change".to_owned(),
                    payload: serde_json::json!({
                        "kind": "image",
                        "imagePath": img_path.to_string_lossy(),
                        "thumbPath": thumb_path.is_file().then(|| thumb_path.to_string_lossy().into_owned()),
                        "width": width,
                        "height": height,
                        "hash": hash,
                        "sourceApp": source_app,
                        "timestamp": timestamp,
                    }),
                    target_extension_id: Some(ext_id),
                });
            }
        }
        ClipboardCaptured::Files { paths, source_app } => {
            if paths.is_empty() {
                return;
            }
            let hash = hex_digest(b"F:", paths.join("\n").as_bytes());
            let count = paths.len();
            EVENT_HOST.dispatch_event(ExtensionEvent {
                event_type: "clipboard.change".to_owned(),
                payload: serde_json::json!({
                    "kind": "files",
                    "files": paths,
                    "count": count,
                    "hash": hash,
                    "sourceApp": source_app,
                    "timestamp": timestamp,
                }),
                target_extension_id: None,
            });
        }
    }
}

fn ensure_clipboard_worker(state: &ClipboardProducerState) -> mpsc::SyncSender<()> {
    state
        .tx
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<()>(16);
            let _ = std::thread::Builder::new()
                .name("mioclip-ev-clip".into())
                .spawn(move || {
                    while rx.recv().is_ok() {
                        std::thread::sleep(Duration::from_millis(30));
                        while rx.try_recv().is_ok() {}
                        dispatch_clipboard_capture();
                    }
                });
            tx
        })
        .clone()
}

struct TimerMinuteHandle {
    stop: Arc<(Mutex<bool>, Condvar)>,
}

impl Drop for TimerMinuteHandle {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.stop;
        if let Ok(mut stopped) = lock.lock() {
            *stopped = true;
            cvar.notify_all();
        }
    }
}

static TIMER_MINUTE_PRODUCER: LazyLock<Mutex<Option<TimerMinuteHandle>>> =
    LazyLock::new(|| Mutex::new(None));

fn start_timer_minute_producer() -> Option<TimerMinuteHandle> {
    let stop = Arc::new((Mutex::new(false), Condvar::new()));
    let stop_bg = Arc::clone(&stop);
    std::thread::Builder::new()
        .name("mioclip-ev-timer".into())
        .spawn(move || {
            let (lock, cvar) = &*stop_bg;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if *guard {
                    break;
                }
                let now_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let wait_secs = (60 - (now_secs % 60)).max(1);
                let (next_guard, wait_res) = cvar
                    .wait_timeout(guard, Duration::from_secs(wait_secs))
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_guard;
                if *guard {
                    break;
                }
                if wait_res.timed_out() {
                    let ts_ms = now_millis();
                    let epoch_sec = ts_ms / 1000;
                    EVENT_HOST.dispatch_event(ExtensionEvent {
                        event_type: "timer.minute".to_owned(),
                        payload: serde_json::json!({
                            "timestamp": ts_ms,
                            "epochSec": epoch_sec,
                        }),
                        target_extension_id: None,
                    });
                }
            }
        })
        .ok()?;
    Some(TimerMinuteHandle { stop })
}

fn update_producers(active: &HashSet<String>, by_event: &HashMap<String, Vec<EventExtSpec>>) {
    {
        let mut state = CLIPBOARD_PRODUCER.lock().unwrap_or_else(|e| e.into_inner());
        let want_clip = active.contains("clipboard.change");
        if want_clip {
            state.subscribers = by_event
                .get("clipboard.change")
                .into_iter()
                .flatten()
                .filter_map(|s| {
                    let data_root = s.data_dir.as_ref()?;
                    let ext_dir =
                        mioclip_exec::storage::extension_data_dir(data_root, &s.extension_id);
                    Some((s.extension_id.clone(), ext_dir))
                })
                .collect();
            if state.monitor.is_none() {
                let tx = ensure_clipboard_worker(&state);
                match ClipboardMonitor::start(move || {
                    let _ = tx.try_send(());
                }) {
                    Ok(mon) => state.monitor = Some(mon),
                    Err(e) => {
                        tracing::warn!(error = %e, "failed to start clipboard event producer");
                    }
                }
            }
        } else {
            state.subscribers.clear();
            state.monitor = None;
        }
    }
    {
        let mut timer_state = TIMER_MINUTE_PRODUCER
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if active.contains("timer.minute") {
            if timer_state.is_none() {
                *timer_state = start_timer_minute_producer();
            }
        } else {
            *timer_state = None;
        }
    }
}

static EVENT_HOST_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static EVENT_HOST: LazyLock<ExtensionEventHost> = LazyLock::new(|| {
    EVENT_HOST_STARTED.store(true, std::sync::atomic::Ordering::Release);
    ExtensionEventHost::spawn(Box::new(update_producers))
});

/// Requests garbage collection on already-started stateful event VMs without spawning the host.
pub fn collect_garbage() {
    if EVENT_HOST_STARTED.load(std::sync::atomic::Ordering::Acquire) {
        EVENT_HOST.collect_garbage();
    }
}

/// Dispatches an `extension.installed` lifecycle event exclusively to `ext_id`.
pub fn dispatch_extension_installed(
    ext_id: &str,
    reason: &str,
    version: Option<&str>,
    previous_version: Option<&str>,
    batch: bool,
) {
    if !EVENT_HOST_STARTED.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }
    EVENT_HOST.dispatch_event(ExtensionEvent {
        event_type: "extension.installed".to_owned(),
        payload: serde_json::json!({
            "reason": reason,
            "version": version,
            "previousVersion": previous_version,
            "batch": batch,
            "timestamp": now_millis(),
        }),
        target_extension_id: Some(ext_id.to_owned()),
    });
}

/// Synchronizes subscribed stateful event extensions and starts/stops OS producers on demand.
pub fn sync_extensions(entries: &[ExtensionEntry], prefs: &Settings) {
    let storage_dir = mioclip_runtime::settings::storage_dir();
    let sync_storage_dir = mioclip_runtime::settings::sync_storage_dir();
    let secret_storage_dir = mioclip_runtime::settings::secret_storage_dir();
    let data_dir = mioclip_runtime::settings::extension_data_dir();

    let mut specs = Vec::new();
    for entry in entries {
        if !entry.is_enabled() {
            continue;
        }
        let Some(ext) = entry.extension.as_ref() else {
            continue;
        };
        if ext.events.is_empty() {
            continue;
        }
        let ext_id = entry.identifier.clone().unwrap_or_else(|| ext.name.clone());
        let Some(script_source) = super::find_module_script_source(&ext.actions) else {
            continue;
        };
        let stored = prefs.merged_extension_options_for(&ext_id);
        let options = (*catalog::resolve_extension_options(ext, stored.as_ref())).clone();
        let boolean_options = (*catalog::resolve_boolean_options(ext)).clone();
        let number_options = (*catalog::resolve_number_options(ext)).clone();
        let opts_json = serde_json::to_string(&options).unwrap_or_default();
        let fingerprint = format!(
            "{:?}|{}|{:?}|{:?}|{:?}|{}",
            script_source,
            entry.path.display(),
            ext.version,
            ext.events,
            ext.entitlements,
            opts_json
        );
        specs.push(EventExtSpec {
            extension_id: ext_id,
            fingerprint,
            script_source,
            base_dir: (!entry.path.as_os_str().is_empty()).then(|| entry.path.clone()),
            events: ext.events.clone(),
            entitlements: ext.entitlements.clone(),
            options,
            boolean_options,
            number_options,
            storage_dir: storage_dir.clone(),
            sync_storage_dir: sync_storage_dir.clone(),
            secret_storage_dir: secret_storage_dir.clone(),
            data_dir: data_dir.clone(),
        });
    }
    EVENT_HOST.sync_extensions(specs);
}
