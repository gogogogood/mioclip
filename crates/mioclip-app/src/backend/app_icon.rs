//! Cross-platform native app/file icon extractor for `appicon:<path>`.
//!
//! References `mio-proxy`'s `process_icon.rs`: uses only native OS APIs already linked
//! by `mioclip-app` (`windows` on Windows, `objc2-app-kit` on macOS, `.desktop`/PNG scan
//! on Linux) plus `image`'s PNG encoder and `base64` — zero extra crates.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use base64::{Engine as _, engine::general_purpose::STANDARD};
use nsh_core::prelude::{global, spawn, timer};

pub const APP_ICON_PREFIX: &str = "appicon:";

const CACHE_CAPACITY: usize = 256;
#[cfg(target_os = "macos")]
const PREFETCH_WORKERS: usize = 1;
#[cfg(not(target_os = "macos"))]
const PREFETCH_WORKERS: usize = 2;
const APP_ICON_READY_COALESCE: Duration = Duration::from_millis(40);
#[cfg(any(windows, target_os = "macos"))]
const ICON_PIXELS: usize = 128;

struct CacheEntry {
    data_uri: Option<String>,
    last_used: u64,
}

#[derive(Default)]
struct AppIconCache {
    entries: HashMap<String, CacheEntry>,
    tick: u64,
}

impl AppIconCache {
    fn get(&mut self, key: &str) -> Option<&Option<String>> {
        if self.entries.contains_key(key) {
            self.tick = self.tick.wrapping_add(1);
            let tick = self.tick;
            if let Some(entry) = self.entries.get_mut(key) {
                entry.last_used = tick;
                return Some(&entry.data_uri);
            }
        }
        None
    }

    fn insert(&mut self, key: String, data_uri: Option<String>) {
        if self.entries.len() >= CACHE_CAPACITY
            && !self.entries.contains_key(&key)
            && let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone())
        {
            self.entries.remove(&oldest_key);
        }
        self.tick = self.tick.wrapping_add(1);
        let last_used = self.tick;
        self.entries.insert(
            key,
            CacheEntry {
                data_uri,
                last_used,
            },
        );
    }
}

fn global_cache() -> &'static Mutex<AppIconCache> {
    static CACHE: OnceLock<Mutex<AppIconCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(AppIconCache::default()))
}

struct PrefetchQueue {
    queue: Mutex<VecDeque<String>>,
    cv: Condvar,
}

fn prefetch_queue() -> &'static PrefetchQueue {
    static POOL: OnceLock<PrefetchQueue> = OnceLock::new();
    POOL.get_or_init(|| PrefetchQueue {
        queue: Mutex::new(VecDeque::new()),
        cv: Condvar::new(),
    })
}

fn in_flight() -> &'static Mutex<HashSet<String>> {
    static IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
struct AppIconCacheRevision(u64);

fn notify_channel() -> &'static (async_channel::Sender<()>, async_channel::Receiver<()>) {
    static CH: OnceLock<(async_channel::Sender<()>, async_channel::Receiver<()>)> = OnceLock::new();
    CH.get_or_init(|| async_channel::bounded(1))
}

fn notify_app_icon_ready() {
    let _ = notify_channel().0.try_send(());
}

/// Reactive revision bumped whenever a native app icon finishes extracting into cache.
pub fn app_icon_cache_revision() -> u64 {
    global::<AppIconCacheRevision>().get().0
}

/// Starts a single per-engine-thread pump that wakes reactive views when icons finish extracting.
pub fn ensure_app_icon_cache_pump() {
    thread_local! {
        static PUMP_STARTED: Cell<bool> = const { Cell::new(false) };
    }
    let should_start = PUMP_STARTED.with(|flag| {
        if flag.get() {
            false
        } else {
            flag.set(true);
            true
        }
    });
    if !should_start {
        return;
    }
    let rx = notify_channel().1.clone();
    spawn(async move {
        while rx.recv().await.is_ok() {
            timer(APP_ICON_READY_COALESCE).await;
            while rx.try_recv().is_ok() {}
            let cur = global::<AppIconCacheRevision>().get().0;
            global::<AppIconCacheRevision>().set(AppIconCacheRevision(cur.wrapping_add(1)));
        }
    });
}

/// Parses `"appicon:<path>"` (case-insensitive prefix) into a trimmed non-empty path.
pub fn parse_app_icon_path(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if !trimmed
        .get(..APP_ICON_PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(APP_ICON_PREFIX))
    {
        return None;
    }
    let path = trimmed[APP_ICON_PREFIX.len()..].trim();
    (!path.is_empty()).then(|| path.to_owned())
}

/// Returns the cached PNG data URI for `path` without blocking on OS extraction.
pub fn get_cached_app_icon(path: &str) -> Option<String> {
    let key = path.trim();
    if key.is_empty() {
        return None;
    }
    let mut cache = match global_cache().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    cache.get(key).and_then(Clone::clone)
}

fn has_cached_entry(key: &str) -> bool {
    let mut cache = match global_cache().lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    cache.get(key).is_some()
}

fn ensure_prefetch_workers() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        for idx in 0..PREFETCH_WORKERS {
            let _ = std::thread::Builder::new()
                .name(format!("app-icon-extract-{idx}"))
                .spawn(|| {
                    #[cfg(windows)]
                    let _com = ComAptGuard::init();

                    let pool = prefetch_queue();
                    loop {
                        let next = {
                            let mut q = match pool.queue.lock() {
                                Ok(g) => g,
                                Err(e) => e.into_inner(),
                            };
                            while q.is_empty() {
                                q = match pool.cv.wait(q) {
                                    Ok(g) => g,
                                    Err(e) => e.into_inner(),
                                };
                            }
                            q.pop_front()
                        };
                        let Some(path) = next else {
                            continue;
                        };
                        let uri = extract_app_icon_data_uri(&path);
                        let has_uri = uri.is_some();
                        {
                            let mut cache = match global_cache().lock() {
                                Ok(guard) => guard,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            cache.insert(path.clone(), uri);
                        }
                        if let Ok(mut guard) = in_flight().lock() {
                            guard.remove(&path);
                        }
                        if has_uri {
                            notify_app_icon_ready();
                        }
                    }
                });
        }
    });
}

/// Lazily schedules native icon extraction for `path` on a bounded worker pool.
pub fn prefetch_app_icon(path: &str) {
    if cfg!(test) {
        return;
    }
    let key = path.trim();
    if key.is_empty() || has_cached_entry(key) {
        return;
    }
    if let Ok(mut guard) = in_flight().lock()
        && !guard.insert(key.to_owned())
    {
        return;
    }
    ensure_prefetch_workers();
    let pool = prefetch_queue();
    if let Ok(mut q) = pool.queue.lock() {
        q.push_back(key.to_owned());
        pool.cv.notify_one();
    }
}

/// Encodes tightly-packed 8-bit RGBA pixels into a PNG buffer using the workspace `image` crate.
pub fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    use image::ImageEncoder as _;
    use image::codecs::png::PngEncoder;

    let expected_len = (width as usize)
        .checked_mul(4)?
        .checked_mul(height as usize)?;
    if width == 0 || height == 0 || rgba.len() != expected_len {
        return None;
    }
    let mut out = Vec::with_capacity(expected_len / 2 + 64);
    let encoder = PngEncoder::new(&mut out);
    encoder
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .ok()?;
    Some(out)
}

/// Validates and normalizes a Windows local absolute path.
/// Rejects UNC paths, relative paths, and paths shorter than a drive root.
#[cfg(any(windows, test))]
pub(crate) fn normalize_windows_local_path(raw: &str) -> Option<String> {
    let mut s = raw.trim().trim_matches('"');
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        s = stripped;
    }
    let bytes = s.as_bytes();
    if bytes.len() < 3 {
        return None;
    }
    if !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    if bytes[2] != b'\\' && bytes[2] != b'/' {
        return None;
    }
    Some(s.replace('/', r"\"))
}

/// Walks an absolute macOS path upward to locate its enclosing `.app` bundle root.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn extract_macos_app_bundle_root(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    let mut current = std::path::Path::new(trimmed);
    loop {
        if let Some(ext) = current.extension().and_then(|e| e.to_str())
            && ext.eq_ignore_ascii_case("app")
        {
            return Some(current.to_string_lossy().into_owned());
        }
        current = current.parent()?;
    }
}

#[cfg(windows)]
struct ComAptGuard {
    should_uninit: bool,
}

#[cfg(windows)]
impl ComAptGuard {
    fn init() -> Self {
        use windows::Win32::Foundation::{S_FALSE, S_OK};
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self {
            should_uninit: hr == S_OK || hr == S_FALSE,
        }
    }
}

#[cfg(windows)]
impl Drop for ComAptGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

/// Expands `%VAR%` environment variable placeholders safely in Windows shortcut paths.
#[cfg(any(windows, test))]
pub(crate) fn expand_windows_env_vars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 1..];
        let Some(end) = after_start.find('%') else {
            out.push_str(&rest[start..]);
            return out;
        };
        let var = &after_start[..end];
        if !var.is_empty()
            && let Ok(val) = std::env::var(var)
        {
            out.push_str(&val);
        } else {
            out.push('%');
            out.push_str(var);
            out.push('%');
        }
        rest = &after_start[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(windows)]
pub(crate) fn extract_app_icon_data_uri(raw_path: &str) -> Option<String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::Path;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetObjectW, HGDIOBJ, SelectObject,
    };
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, GetDriveTypeW};
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{
        ExtractIconExW, IShellItemImageFactory, IShellLinkW, SHCreateItemFromParsingName,
        SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW, SIIGBF_ICONONLY, ShellLink,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DI_NORMAL, DestroyIcon, DrawIconEx, HICON, PrivateExtractIconsW,
    };
    use windows::core::{Interface, PCWSTR};

    const DRIVE_REMOTE: u32 = 4;

    fn wide_nul(s: &str) -> Vec<u16> {
        OsString::from(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn decode_wide_nul(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        OsString::from_wide(&buf[..len])
            .to_string_lossy()
            .into_owned()
    }

    fn is_safe_local_existing_path(raw: &str) -> Option<String> {
        let normalized = normalize_windows_local_path(raw)?;
        let drive_root = format!(r"{}:\", &normalized[..1]);
        let drive_w = wide_nul(&drive_root);
        if unsafe { GetDriveTypeW(PCWSTR(drive_w.as_ptr())) } == DRIVE_REMOTE {
            return None;
        }
        Path::new(&normalized).exists().then_some(normalized)
    }

    fn extract_icon_at(path: &str, index: i32) -> HICON {
        let path_w = wide_nul(path);
        if path_w.len() <= 260 {
            let mut sz = [0u16; 260];
            sz[..path_w.len()].copy_from_slice(&path_w);
            let mut icons = [HICON::default(); 1];
            let mut icon_id: u32 = 0;
            let count = unsafe {
                PrivateExtractIconsW(
                    &sz,
                    index,
                    ICON_PIXELS as i32,
                    ICON_PIXELS as i32,
                    Some(&mut icons),
                    Some(&raw mut icon_id),
                    0,
                )
            };
            if count > 0 && count != u32::MAX && !icons[0].is_invalid() {
                return icons[0];
            }
        }
        let mut large = HICON::default();
        let mut small = HICON::default();
        let extracted = unsafe {
            ExtractIconExW(
                PCWSTR(path_w.as_ptr()),
                index,
                Some(&mut large),
                Some(&mut small),
                1,
            )
        };
        if extracted > 0 && extracted != u32::MAX {
            if !large.is_invalid() {
                if !small.is_invalid() {
                    let _ = unsafe { DestroyIcon(small) };
                }
                return large;
            }
            if !small.is_invalid() {
                return small;
            }
        }
        HICON::default()
    }

    // Extracts a crisp high-DPI icon PNG via IShellItemImageFactory (128x128).
    fn extract_shell_item_png(path: &str) -> Option<Vec<u8>> {
        let path_w = wide_nul(path);
        let factory: IShellItemImageFactory =
            unsafe { SHCreateItemFromParsingName(PCWSTR(path_w.as_ptr()), None) }.ok()?;
        let hbmp = unsafe {
            factory.GetImage(
                SIZE {
                    cx: ICON_PIXELS as i32,
                    cy: ICON_PIXELS as i32,
                },
                SIIGBF_ICONONLY,
            )
        }
        .ok()?;
        if hbmp.is_invalid() {
            return None;
        }
        let extracted = unsafe {
            let mut bm = BITMAP::default();
            let got = GetObjectW(
                HGDIOBJ(hbmp.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some((&raw mut bm).cast()),
            );
            if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
                let _ = DeleteObject(HGDIOBJ(hbmp.0));
                return None;
            }
            let w = bm.bmWidth as u32;
            let h = bm.bmHeight as u32;
            if w > 512 || h > 512 {
                let _ = DeleteObject(HGDIOBJ(hbmp.0));
                return None;
            }
            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(hbmp.0));
                return None;
            }
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [std::mem::zeroed(); 1],
            };
            let pixel_bytes = (w as usize) * (h as usize) * 4;
            let mut buf = vec![0u8; pixel_bytes];
            let lines = GetDIBits(
                hdc,
                hbmp,
                0,
                h,
                Some(buf.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(hdc);
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            if lines == 0 {
                return None;
            }
            let mut any_alpha = false;
            for px in buf.as_chunks_mut::<4>().0 {
                let b = px[0];
                let g = px[1];
                let r = px[2];
                let a = px[3];
                if a != 0 {
                    any_alpha = true;
                }
                if a > 0 && a < 255 {
                    let af = a as f32 / 255.0;
                    px[0] = ((r as f32 / af).round()).clamp(0.0, 255.0) as u8;
                    px[1] = ((g as f32 / af).round()).clamp(0.0, 255.0) as u8;
                    px[2] = ((b as f32 / af).round()).clamp(0.0, 255.0) as u8;
                } else {
                    px[0] = r;
                    px[1] = g;
                    px[2] = b;
                }
                px[3] = a;
            }
            if !any_alpha {
                for px in buf.as_chunks_mut::<4>().0 {
                    if (px[0] | px[1] | px[2]) != 0 {
                        px[3] = 255;
                    }
                }
            }
            Some((w, h, buf))
        };
        let (w, h, rgba) = extracted?;
        encode_rgba_png(w, h, &rgba)
    }

    fn extract_sh_file_icon(path: &str) -> HICON {
        let path_w = wide_nul(path);
        let mut shfi = SHFILEINFOW::default();
        let res = unsafe {
            SHGetFileInfoW(
                PCWSTR(path_w.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut shfi),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        if res != 0 && !shfi.hIcon.is_invalid() {
            shfi.hIcon
        } else {
            HICON::default()
        }
    }

    // Resolves Windows `.lnk` shortcuts via IShellLinkW so the extracted icon
    // comes from the target or custom IconLocation WITHOUT the shortcut arrow badge.
    fn extract_lnk_target_icon(lnk_path_w: &[u16]) -> (HICON, Option<String>) {
        let Ok(link) =
            (unsafe { CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) })
        else {
            return (HICON::default(), None);
        };
        let Ok(persist) = link.cast::<IPersistFile>() else {
            return (HICON::default(), None);
        };
        if unsafe { persist.Load(PCWSTR(lnk_path_w.as_ptr()), STGM_READ) }.is_err() {
            return (HICON::default(), None);
        }

        let mut icon_buf = [0u16; 1024];
        let mut icon_idx: i32 = 0;
        if unsafe { link.GetIconLocation(&mut icon_buf, &mut icon_idx) }.is_ok() {
            let expanded = expand_windows_env_vars(&decode_wide_nul(&icon_buf));
            if let Some(icon_path) = is_safe_local_existing_path(&expanded) {
                let ic = extract_icon_at(&icon_path, icon_idx);
                if !ic.is_invalid() {
                    return (ic, None);
                }
            }
        }

        let mut target_buf = [0u16; 1024];
        if unsafe { link.GetPath(&mut target_buf, std::ptr::null_mut(), 0) }.is_ok() {
            let expanded = expand_windows_env_vars(&decode_wide_nul(&target_buf));
            if let Some(target_path) = is_safe_local_existing_path(&expanded) {
                let lower = target_path.to_ascii_lowercase();
                if lower.ends_with(".exe") || lower.ends_with(".ico") || lower.ends_with(".dll") {
                    let ic = extract_icon_at(&target_path, 0);
                    if !ic.is_invalid() {
                        return (ic, None);
                    }
                }
                return (HICON::default(), Some(target_path));
            }
        }

        (HICON::default(), None)
    }

    let normalized = is_safe_local_existing_path(raw_path)?;

    // Ensure COM is initialized even if invoked directly outside the worker pool (e.g. tests).
    let _com = ComAptGuard::init();

    let path_w = wide_nul(&normalized);
    let lower = normalized.to_ascii_lowercase();
    let (mut icon, fallback_target) = if lower.ends_with(".lnk") {
        extract_lnk_target_icon(&path_w)
    } else if lower.ends_with(".exe") || lower.ends_with(".ico") {
        (extract_icon_at(&normalized, 0), None)
    } else {
        (HICON::default(), None)
    };

    if icon.is_invalid() {
        let target = fallback_target.as_deref().unwrap_or(&normalized);
        if let Some(png) = extract_shell_item_png(target) {
            return Some(format!("data:image/png;base64,{}", STANDARD.encode(png)));
        }
        icon = extract_sh_file_icon(target);
    }

    if icon.is_invalid() {
        return None;
    }

    let size = ICON_PIXELS as i32;
    let pixel_bytes = ICON_PIXELS * ICON_PIXELS * 4;
    let mut rgba = vec![0u8; pixel_bytes];

    let rendered = unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.is_invalid() {
            let _ = DestroyIcon(icon);
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed(); 1],
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(hdc);
            let _ = DestroyIcon(icon);
            return None;
        };
        if dib.is_invalid() || bits.is_null() {
            if !dib.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(dib.0));
            }
            let _ = DeleteDC(hdc);
            let _ = DestroyIcon(icon);
            return None;
        }
        let old_obj = SelectObject(hdc, HGDIOBJ(dib.0));
        std::ptr::write_bytes(bits.cast::<u8>(), 0, pixel_bytes);
        let draw_ok = DrawIconEx(hdc, 0, 0, icon, size, size, 0, None, DI_NORMAL).is_ok();
        if draw_ok {
            let src = std::slice::from_raw_parts(bits.cast::<u8>(), pixel_bytes);
            let mut any_alpha = false;
            for i in (0..pixel_bytes).step_by(4) {
                let b = src[i];
                let g = src[i + 1];
                let r = src[i + 2];
                let a = src[i + 3];
                if a != 0 {
                    any_alpha = true;
                }
                rgba[i] = r;
                rgba[i + 1] = g;
                rgba[i + 2] = b;
                rgba[i + 3] = a;
            }
            if !any_alpha {
                for i in (0..pixel_bytes).step_by(4) {
                    if (rgba[i] | rgba[i + 1] | rgba[i + 2]) != 0 {
                        rgba[i + 3] = 255;
                    }
                }
            }
        }
        let _ = SelectObject(hdc, old_obj);
        let _ = DeleteObject(HGDIOBJ(dib.0));
        let _ = DeleteDC(hdc);
        let _ = DestroyIcon(icon);
        draw_ok
    };

    if !rendered {
        return None;
    }
    let png = encode_rgba_png(ICON_PIXELS as u32, ICON_PIXELS as u32, &rgba)?;
    Some(format!("data:image/png;base64,{}", STANDARD.encode(png)))
}

#[cfg(target_os = "macos")]
pub(crate) fn extract_app_icon_data_uri(raw_path: &str) -> Option<String> {
    use objc2::AnyThread;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBitmapImageRep, NSCalibratedRGBColorSpace, NSCompositingOperation,
        NSGraphicsContext, NSWorkspace,
    };
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};

    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let resolved = extract_macos_app_bundle_root(trimmed)
        .filter(|p| std::path::Path::new(p).exists())
        .or_else(|| {
            std::path::Path::new(trimmed)
                .exists()
                .then(|| trimmed.to_owned())
        })?;

    autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        let image = workspace.iconForFile(&NSString::from_str(&resolved));
        let px = ICON_PIXELS as isize;
        let rep = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                px,
                px,
                8,
                4,
                true,
                false,
                NSCalibratedRGBColorSpace,
                0,
                0,
            )
        }?;

        let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
        NSGraphicsContext::saveGraphicsState_class();
        NSGraphicsContext::setCurrentContext(Some(&ctx));
        let dst = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(ICON_PIXELS as f64, ICON_PIXELS as f64),
        );
        let zero = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
        image.drawInRect_fromRect_operation_fraction(
            dst,
            zero,
            NSCompositingOperation::SourceOver,
            1.0,
        );
        ctx.flushGraphics();
        NSGraphicsContext::restoreGraphicsState_class();

        let props = NSDictionary::new();
        let png_data =
            unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &props) }?;
        let bytes = png_data.to_vec();
        if bytes.is_empty() {
            return None;
        }
        Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
    })
}

#[cfg(target_os = "linux")]
fn extract_basename(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"');
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .trim()
        .to_owned()
}

#[cfg(target_os = "linux")]
fn parse_desktop_entry_icon(content: &str) -> (Option<String>, Option<String>) {
    let mut in_entry = false;
    let mut exec_bin: Option<String> = None;
    let mut icon_val: Option<String> = None;
    for line in content.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_entry = t == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(val) = t.strip_prefix("Exec=") {
            let first = val.split_whitespace().next().unwrap_or("");
            let bin = extract_basename(first).to_ascii_lowercase();
            if !bin.is_empty() {
                exec_bin = Some(bin);
            }
        } else if let Some(val) = t.strip_prefix("Icon=") {
            let ic = val.trim();
            if !ic.is_empty() {
                icon_val = Some(ic.to_owned());
            }
        }
    }
    (exec_bin, icon_val)
}

#[cfg(target_os = "linux")]
fn build_linux_desktop_icon_map() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut dirs = vec![
        std::path::PathBuf::from("/usr/share/applications"),
        std::path::PathBuf::from("/usr/local/share/applications"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        dirs.insert(
            0,
            std::path::PathBuf::from(home).join(".local/share/applications"),
        );
    }

    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if meta.len() == 0 || meta.len() > 64 * 1024 {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            let (exec_bin, icon_val) = parse_desktop_entry_icon(&content);
            if let (Some(bin), Some(ic)) = (exec_bin, icon_val) {
                map.entry(bin).or_insert(ic);
            }
        }
    }
    map
}

#[cfg(target_os = "linux")]
fn resolve_linux_png_path(icon: &str) -> Option<std::path::PathBuf> {
    let as_path = std::path::Path::new(icon);
    if as_path.is_absolute() {
        let is_png = as_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("png"));
        return (is_png && as_path.is_file()).then(|| as_path.to_path_buf());
    }

    let mut candidates = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        for sz in ["48x48", "32x32", "64x64"] {
            candidates.push(format!(
                "{home}/.local/share/icons/hicolor/{sz}/apps/{icon}.png"
            ));
        }
    }
    for sz in ["48x48", "32x32", "64x64", "128x128"] {
        candidates.push(format!("/usr/share/icons/hicolor/{sz}/apps/{icon}.png"));
    }
    candidates.push(format!("/usr/share/pixmaps/{icon}.png"));

    candidates
        .into_iter()
        .map(std::path::PathBuf::from)
        .find(|p| p.is_file())
}

#[cfg(target_os = "linux")]
pub(crate) fn extract_app_icon_data_uri(raw_path: &str) -> Option<String> {
    static DESKTOP_MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return None;
    }

    let icon_name = if trimmed.to_ascii_lowercase().ends_with(".desktop") {
        let path = std::path::Path::new(trimmed);
        if !path.is_file() {
            return None;
        }
        let meta = std::fs::metadata(path).ok()?;
        if meta.len() == 0 || meta.len() > 64 * 1024 {
            return None;
        }
        let content = std::fs::read_to_string(path).ok()?;
        let (_, icon_val) = parse_desktop_entry_icon(&content);
        icon_val?
    } else {
        let base = extract_basename(trimmed).to_ascii_lowercase();
        if base.is_empty() {
            return None;
        }
        let map = DESKTOP_MAP.get_or_init(build_linux_desktop_icon_map);
        map.get(&base).cloned().unwrap_or(base)
    };

    let png_path = resolve_linux_png_path(&icon_name)?;
    let meta = std::fs::metadata(&png_path).ok()?;
    if meta.len() == 0 || meta.len() > 256 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&png_path).ok()?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub(crate) fn extract_app_icon_data_uri(_raw_path: &str) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_app_icon_path_handles_case_whitespace_and_empty() {
        assert_eq!(
            parse_app_icon_path(Some(r"appicon:C:\Windows\explorer.exe")),
            Some(r"C:\Windows\explorer.exe".to_owned())
        );
        assert_eq!(
            parse_app_icon_path(Some("  AppIcon: /Applications/Safari.app  ")),
            Some("/Applications/Safari.app".to_owned())
        );
        assert_eq!(parse_app_icon_path(Some("appicon:   ")), None);
        assert_eq!(parse_app_icon_path(Some("rocket")), None);
        assert_eq!(parse_app_icon_path(None), None);
    }

    #[test]
    fn encode_rgba_png_produces_valid_png_structure() {
        let rgba = vec![255u8; 4 * 4 * 4];
        let png = encode_rgba_png(4, 4, &rgba).expect("png bytes");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
        assert!(encode_rgba_png(0, 4, &[]).is_none());
        assert!(encode_rgba_png(2, 2, &[0u8; 4]).is_none());
    }

    #[test]
    fn normalize_windows_local_path_rejects_unc_and_relative() {
        assert_eq!(
            normalize_windows_local_path(r"\\?\C:/Windows/explorer.exe"),
            Some(r"C:\Windows\explorer.exe".to_owned())
        );
        assert_eq!(
            normalize_windows_local_path(r#" "D:\Apps\Folder" "#),
            Some(r"D:\Apps\Folder".to_owned())
        );
        assert!(normalize_windows_local_path(r"\\server\share\foo.exe").is_none());
        assert!(normalize_windows_local_path("explorer.exe").is_none());
    }

    #[test]
    fn extract_macos_app_bundle_root_walks_to_app_dir() {
        assert_eq!(
            extract_macos_app_bundle_root(
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
            ),
            Some("/Applications/Google Chrome.app".to_owned())
        );
        assert_eq!(
            extract_macos_app_bundle_root("/System/Applications/Safari.app"),
            Some("/System/Applications/Safari.app".to_owned())
        );
        assert!(extract_macos_app_bundle_root("/usr/bin/curl").is_none());
        assert!(extract_macos_app_bundle_root("Chrome").is_none());
    }

    #[test]
    fn expand_windows_env_vars_handles_known_unknown_and_unmatched() {
        let key = "MIOCLIP_TEST_ICON_ENV";
        let expected = r"C:\Apps\Demo\app.exe";
        if let Ok(existing) = std::env::var(key) {
            assert_eq!(
                expand_windows_env_vars(&format!("%{key}%\\app.exe")),
                format!("{existing}\\app.exe")
            );
        }
        assert_eq!(
            expand_windows_env_vars(r"%NO_SUCH_MIOCLIP_VAR_999%\x.exe"),
            r"%NO_SUCH_MIOCLIP_VAR_999%\x.exe"
        );
        assert_eq!(
            expand_windows_env_vars(r"C:\unterminated%VAR"),
            r"C:\unterminated%VAR"
        );
        assert_eq!(expand_windows_env_vars(expected), expected);
    }

    #[cfg(windows)]
    #[test]
    fn extract_app_icon_data_uri_extracts_explorer_icon() {
        fn png_dims(uri: &str) -> (u32, u32) {
            let b64 = uri.strip_prefix("data:image/png;base64,").unwrap();
            let bytes = STANDARD.decode(b64).expect("valid base64");
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert_eq!(&bytes[12..16], b"IHDR");
            let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
            let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
            (w, h)
        }

        let key = r"C:\Windows\explorer.exe";
        if std::path::Path::new(key).exists() {
            let uri = extract_app_icon_data_uri(key).expect("explorer icon data URI");
            assert_eq!(png_dims(&uri), (128, 128));
        }

        let dir = r"C:\Windows";
        if std::path::Path::new(dir).exists() {
            let uri = extract_app_icon_data_uri(dir).expect("folder icon data URI");
            assert_eq!(png_dims(&uri), (128, 128));
        }
    }
}
