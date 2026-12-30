//! Cross-platform event-driven clipboard change monitor, privacy-aware text/image
//! snapshot reader, and internal-write suppression guard.

use std::sync::atomic::{AtomicU32, Ordering};

/// Maximum PNG payload captured from the clipboard (16 MiB).
pub const MAX_HISTORY_PNG_BYTES: usize = 16 * 1024 * 1024;
/// Maximum raw `CF_DIB` payload decoded from the clipboard (32 MiB).
pub const MAX_HISTORY_DIB_BYTES: usize = 32 * 1024 * 1024;
/// Maximum width or height accepted when decoding a `CF_DIB` bitmap.
pub const MAX_HISTORY_IMAGE_DIM: u32 = 8192;

static INTERNAL_WRITE_DEPTH: AtomicU32 = AtomicU32::new(0);
static LAST_INTERNAL_SEQ: AtomicU32 = AtomicU32::new(0);
static LAST_INTERNAL_TICK_MS: AtomicU32 = AtomicU32::new(0);

/// RAII guard marking clipboard mutations performed internally by MioClip
/// (selection fallback `Ctrl+C`/restore, transient writes, paste-from-history)
/// so [`ClipboardMonitor`] ignores them instead of polluting history.
pub struct InternalClipboardGuard;

impl Drop for InternalClipboardGuard {
    fn drop(&mut self) {
        mark_internal_clipboard_write();
        let mut cur = INTERNAL_WRITE_DEPTH.load(Ordering::Acquire);
        while cur > 0 {
            match INTERNAL_WRITE_DEPTH.compare_exchange_weak(
                cur,
                cur - 1,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(next) => cur = next,
            }
        }
    }
}

/// Begins a scoped internal clipboard operation that suppresses monitor events.
pub fn begin_internal_write() -> InternalClipboardGuard {
    INTERNAL_WRITE_DEPTH.fetch_add(1, Ordering::AcqRel);
    InternalClipboardGuard
}

/// Stamps the current clipboard sequence number and tick count as an internal write.
pub fn mark_internal_clipboard_write() {
    LAST_INTERNAL_SEQ.store(clipboard_sequence_now(), Ordering::Release);
    LAST_INTERNAL_TICK_MS.store(current_tick_ms(), Ordering::Release);
}

/// Returns `true` when `seq` corresponds to an active or very recent (<400 ms) internal write.
pub fn is_internal_clipboard_change(seq: u32) -> bool {
    if INTERNAL_WRITE_DEPTH.load(Ordering::Acquire) > 0 {
        return true;
    }
    let last_seq = LAST_INTERNAL_SEQ.load(Ordering::Acquire);
    let last_tick = LAST_INTERNAL_TICK_MS.load(Ordering::Acquire);
    seq != 0 && seq == last_seq && current_tick_ms().wrapping_sub(last_tick) < 400
}

fn current_tick_ms() -> u32 {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        crate::win::tick_count()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        0
    }
}

/// Returns the platform clipboard change sequence counter (or `0` when unsupported).
pub fn clipboard_sequence_now() -> u32 {
    #[cfg(windows)]
    {
        unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        crate::capture::clipboard::change_count()
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        0
    }
}

/// Snapshot captured from the system clipboard for history persistence.
#[derive(Debug, Clone)]
pub enum ClipboardCaptured {
    Text {
        text: String,
        source_app: String,
    },
    Image {
        png_bytes: Option<Vec<u8>>,
        rgba: Option<(Vec<u8>, u32, u32)>,
        source_app: String,
    },
    Files {
        paths: Vec<String>,
        source_app: String,
    },
}

/// Attempts to bring `hwnd` to the foreground so a subsequent paste targets the previous window.
pub fn focus_window_for_paste(hwnd: isize) -> bool {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        use windows::Win32::UI::WindowsAndMessaging::{
            ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, GetForegroundWindow,
            GetWindowThreadProcessId, IsIconic, IsWindow, SW_RESTORE, SetForegroundWindow,
            ShowWindow,
        };

        struct ThreadInputGuard {
            cur_tid: u32,
            fg_tid: u32,
            attached: bool,
        }

        impl Drop for ThreadInputGuard {
            fn drop(&mut self) {
                if self.attached {
                    unsafe {
                        let _ = AttachThreadInput(self.cur_tid, self.fg_tid, false);
                    }
                }
            }
        }

        if hwnd == 0 {
            return false;
        }
        let target = HWND(hwnd as *mut _);
        if !IsWindow(Some(target)).as_bool() {
            return false;
        }
        if IsIconic(target).as_bool() {
            let _ = ShowWindow(target, SW_RESTORE);
        }
        let fg = GetForegroundWindow();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let cur_tid = GetCurrentThreadId();
        let _guard = if fg_tid != 0 && fg_tid != cur_tid {
            let attached = AttachThreadInput(cur_tid, fg_tid, true).as_bool();
            Some(ThreadInputGuard {
                cur_tid,
                fg_tid,
                attached,
            })
        } else {
            None
        };
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = BringWindowToTop(target);
        let ok = SetForegroundWindow(target).as_bool();
        ok || crate::win::foreground_window()
            .is_some_and(|now| crate::win::same_root_window(now, target))
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        if hwnd > 0 {
            crate::win::activate_window(crate::win::to_hwnd(hwnd))
        } else {
            false
        }
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = hwnd;
        false
    }
}

/// Decodes an uncompressed 32-bit (`BI_RGB` / `BI_BITFIELDS`) or 24-bit (`BI_RGB`)
/// Windows `CF_DIB` payload into top-down RGBA bytes.
#[cfg(any(windows, test))]
pub(crate) fn decode_cf_dib_to_rgba(dib: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    if dib.len() < 40 || dib.len() > MAX_HISTORY_DIB_BYTES {
        return None;
    }
    let read_u16 = |off: usize| -> Option<u16> {
        let s = dib.get(off..off + 2)?;
        Some(u16::from_le_bytes([s[0], s[1]]))
    };
    let read_u32 = |off: usize| -> Option<u32> {
        let s = dib.get(off..off + 4)?;
        Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let read_i32 = |off: usize| -> Option<i32> {
        let s = dib.get(off..off + 4)?;
        Some(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };

    let bi_size = read_u32(0)? as usize;
    if bi_size < 40 || bi_size > dib.len() {
        return None;
    }
    let width_i32 = read_i32(4)?;
    let height_i32 = read_i32(8)?;
    let planes = read_u16(12)?;
    let bit_count = read_u16(14)?;
    let compression = read_u32(16)?;

    if planes != 1 || width_i32 <= 0 || height_i32 == 0 || height_i32 == i32::MIN {
        return None;
    }
    let width = width_i32 as u32;
    let top_down = height_i32 < 0;
    let height = height_i32.unsigned_abs();
    if width > MAX_HISTORY_IMAGE_DIM || height > MAX_HISTORY_IMAGE_DIM {
        return None;
    }
    let supported = (bit_count == 32 && (compression == 0 || compression == 3))
        || (bit_count == 24 && compression == 0);
    if !supported {
        return None;
    }

    let mut pixel_offset = bi_size;
    if compression == 3 && bi_size == 40 {
        pixel_offset = pixel_offset.checked_add(12)?;
    }
    let stride = (width as usize)
        .checked_mul(bit_count as usize)?
        .checked_add(31)?
        / 32
        * 4;
    let required = pixel_offset.checked_add(stride.checked_mul(height as usize)?)?;
    if dib.len() < required {
        return None;
    }

    let pixel_count = (width as usize).checked_mul(height as usize)?;
    let out_len = pixel_count.checked_mul(4)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(out_len).ok()?;
    rgba.resize(out_len, 0);
    let mut any_nonzero_alpha = false;

    for dst_y in 0..height as usize {
        let src_y = if top_down {
            dst_y
        } else {
            (height as usize) - 1 - dst_y
        };
        let src_row = &dib[pixel_offset + src_y * stride..pixel_offset + (src_y + 1) * stride];
        let dst_row = &mut rgba[dst_y * (width as usize) * 4..(dst_y + 1) * (width as usize) * 4];
        if bit_count == 32 {
            for x in 0..width as usize {
                let b = src_row[x * 4];
                let g = src_row[x * 4 + 1];
                let r = src_row[x * 4 + 2];
                let a = src_row[x * 4 + 3];
                if a != 0 {
                    any_nonzero_alpha = true;
                }
                dst_row[x * 4] = r;
                dst_row[x * 4 + 1] = g;
                dst_row[x * 4 + 2] = b;
                dst_row[x * 4 + 3] = a;
            }
        } else {
            any_nonzero_alpha = true;
            for x in 0..width as usize {
                let b = src_row[x * 3];
                let g = src_row[x * 3 + 1];
                let r = src_row[x * 3 + 2];
                dst_row[x * 4] = r;
                dst_row[x * 4 + 1] = g;
                dst_row[x * 4 + 2] = b;
                dst_row[x * 4 + 3] = 255;
            }
        }
    }

    if bit_count == 32 && !any_nonzero_alpha {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
    Some((rgba, width, height))
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::mpsc;
    use std::thread::JoinHandle;

    use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::DataExchange::{
        AddClipboardFormatListener, CloseClipboard, GetClipboardData, GetClipboardOwner,
        GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW, RemoveClipboardFormatListener,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::CF_DIB;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
        GetMessageW, GetWindowLongPtrW, HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage,
        RegisterClassW, SetWindowLongPtrW, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_CLIPBOARDUPDATE, WM_CLOSE, WM_DESTROY, WNDCLASSW,
    };
    use windows::core::w;

    use super::{
        ClipboardCaptured, MAX_HISTORY_DIB_BYTES, MAX_HISTORY_PNG_BYTES, decode_cf_dib_to_rgba,
        is_internal_clipboard_change,
    };

    struct OpenGuard;
    impl Drop for OpenGuard {
        fn drop(&mut self) {
            let _ = unsafe { CloseClipboard() };
        }
    }

    fn open_clipboard_briefly() -> Option<OpenGuard> {
        for attempt in 0..3 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Some(OpenGuard);
            }
            if attempt < 2 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        None
    }

    fn format_id(slot: &'static OnceLock<u32>, name: windows::core::PCWSTR) -> u32 {
        *slot.get_or_init(|| unsafe { RegisterClipboardFormatW(name) })
    }

    fn read_hglobal_bounded(format: u32, max_bytes: usize) -> Option<Vec<u8>> {
        let handle = unsafe { GetClipboardData(format) }.ok()?;
        let hglobal = HGLOBAL(handle.0);
        let size = unsafe { GlobalSize(hglobal) };
        if size == 0 || size > max_bytes {
            return None;
        }
        let ptr = unsafe { GlobalLock(hglobal) } as *const u8;
        if ptr.is_null() {
            return None;
        }
        // SAFETY: bounded by GlobalSize(hglobal) and unlocked immediately below.
        let bytes = unsafe { std::slice::from_raw_parts(ptr, size) }.to_vec();
        let _ = unsafe { GlobalUnlock(hglobal) };
        Some(bytes)
    }

    fn privacy_vetoed() -> bool {
        static EXCLUDE: OnceLock<u32> = OnceLock::new();
        static VIEWER_IGNORE: OnceLock<u32> = OnceLock::new();
        static CAN_INCLUDE: OnceLock<u32> = OnceLock::new();

        let excl = format_id(&EXCLUDE, w!("ExcludeClipboardContentFromMonitorProcessing"));
        if excl != 0 && unsafe { IsClipboardFormatAvailable(excl) }.is_ok() {
            return true;
        }
        let ignore = format_id(&VIEWER_IGNORE, w!("Clipboard Viewer Ignore"));
        if ignore != 0 && unsafe { IsClipboardFormatAvailable(ignore) }.is_ok() {
            return true;
        }
        let can_inc = format_id(&CAN_INCLUDE, w!("CanIncludeInClipboardHistory"));
        if can_inc != 0
            && unsafe { IsClipboardFormatAvailable(can_inc) }.is_ok()
            && let Some(bytes) = read_hglobal_bounded(can_inc, 64)
            && bytes.len() >= 4
            && u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) == 0
        {
            return true;
        }
        false
    }

    fn current_source_app() -> String {
        if let Ok(owner) = unsafe { GetClipboardOwner() }
            && !owner.is_invalid()
            && let Some(name) = crate::win::process_name(owner)
        {
            return name;
        }
        crate::win::foreground_window()
            .and_then(crate::win::process_name)
            .unwrap_or_default()
    }

    pub(super) fn read_clipboard_for_history(save_images: bool) -> Option<ClipboardCaptured> {
        let _guard = open_clipboard_briefly()?;
        if privacy_vetoed() {
            return None;
        }
        let source_app = current_source_app();
        if let Some(paths) = crate::capture::clipboard::read_file_drop_locked() {
            return Some(ClipboardCaptured::Files { paths, source_app });
        }
        if let Some(text) = crate::capture::clipboard::read_text_locked()
            && !text.trim().is_empty()
        {
            return Some(ClipboardCaptured::Text { text, source_app });
        }
        if !save_images {
            return None;
        }
        static PNG_FMT: OnceLock<u32> = OnceLock::new();
        let png_fmt = format_id(&PNG_FMT, w!("PNG"));
        if png_fmt != 0
            && unsafe { IsClipboardFormatAvailable(png_fmt) }.is_ok()
            && let Some(png_bytes) = read_hglobal_bounded(png_fmt, MAX_HISTORY_PNG_BYTES)
            && !png_bytes.is_empty()
        {
            return Some(ClipboardCaptured::Image {
                png_bytes: Some(png_bytes),
                rgba: None,
                source_app,
            });
        }
        if unsafe { IsClipboardFormatAvailable(CF_DIB.0 as u32) }.is_ok()
            && let Some(dib_bytes) = read_hglobal_bounded(CF_DIB.0 as u32, MAX_HISTORY_DIB_BYTES)
            && let Some(rgba) = decode_cf_dib_to_rgba(&dib_bytes)
        {
            return Some(ClipboardCaptured::Image {
                png_bytes: None,
                rgba: Some(rgba),
                source_app,
            });
        }
        None
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match msg {
            WM_CLIPBOARDUPDATE => {
                let seq = unsafe { GetClipboardSequenceNumber() };
                if !is_internal_clipboard_change(seq) {
                    let ptr =
                        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const CallbackBox;
                    if !ptr.is_null() {
                        let cb = unsafe { &*ptr };
                        (cb.0)();
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = unsafe { DestroyWindow(hwnd) };
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = unsafe { RemoveClipboardFormatListener(hwnd) };
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }));
        res.unwrap_or_else(|_| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
    }

    struct CallbackBox(Box<dyn Fn() + Send + 'static>);

    pub struct ClipboardMonitor {
        hwnd: usize,
        handle: Option<JoinHandle<()>>,
    }

    impl ClipboardMonitor {
        pub fn start<F: Fn() + Send + 'static>(on_change: F) -> anyhow::Result<Self> {
            let (ready_tx, ready_rx) = mpsc::channel::<anyhow::Result<usize>>();
            let cb_box = Box::new(CallbackBox(Box::new(on_change)));
            let handle = std::thread::Builder::new()
                .name("mioclip-clip-mon".into())
                .stack_size(256 * 1024)
                .spawn(move || {
                    static CLASS_INIT: OnceLock<Result<(), String>> = OnceLock::new();
                    let hinstance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
                    let class_name = w!("MioClipClipboardMonitor");
                    let reg = CLASS_INIT.get_or_init(|| {
                        let wc = WNDCLASSW {
                            lpfnWndProc: Some(wnd_proc),
                            hInstance: hinstance.into(),
                            lpszClassName: class_name,
                            ..Default::default()
                        };
                        let atom = unsafe { RegisterClassW(&wc) };
                        if atom == 0 {
                            let err = std::io::Error::last_os_error();
                            // ERROR_CLASS_ALREADY_EXISTS (1410) is harmless across restarts.
                            if err.raw_os_error() != Some(1410) {
                                return Err(format!("RegisterClassW failed: {err}"));
                            }
                        }
                        Ok(())
                    });
                    if let Err(e) = reg {
                        let _ = ready_tx.send(Err(anyhow::anyhow!(e.clone())));
                        return;
                    }
                    let hwnd = match unsafe {
                        CreateWindowExW(
                            WINDOW_EX_STYLE::default(),
                            class_name,
                            w!("MioClipClipboardMonitor"),
                            WINDOW_STYLE::default(),
                            0,
                            0,
                            0,
                            0,
                            Some(HWND_MESSAGE),
                            None,
                            Some(hinstance.into()),
                            None,
                        )
                    } {
                        Ok(h) if !h.is_invalid() => h,
                        Ok(_) => {
                            let _ = ready_tx.send(Err(anyhow::anyhow!(
                                "CreateWindowExW returned invalid handle"
                            )));
                            return;
                        }
                        Err(e) => {
                            let _ = ready_tx.send(Err(anyhow::anyhow!("CreateWindowExW: {e}")));
                            return;
                        }
                    };

                    let raw_cb = Box::into_raw(cb_box);
                    unsafe {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_cb as isize);
                    }
                    if let Err(e) = unsafe { AddClipboardFormatListener(hwnd) } {
                        unsafe {
                            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                            drop(Box::from_raw(raw_cb));
                            let _ = DestroyWindow(hwnd);
                        }
                        let _ = ready_tx.send(Err(anyhow::anyhow!(
                            "AddClipboardFormatListener failed: {e}"
                        )));
                        return;
                    }

                    if ready_tx.send(Ok(hwnd.0 as usize)).is_err() {
                        unsafe {
                            let _ = RemoveClipboardFormatListener(hwnd);
                            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                            drop(Box::from_raw(raw_cb));
                            let _ = DestroyWindow(hwnd);
                        }
                        return;
                    }

                    let mut msg = MSG::default();
                    loop {
                        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
                        if ret <= 0 {
                            if ret < 0 {
                                tracing::warn!(
                                    error = %std::io::Error::last_os_error(),
                                    "clipboard monitor GetMessageW exited with error"
                                );
                            }
                            break;
                        }
                        let _ = unsafe { TranslateMessage(&msg) };
                        unsafe { DispatchMessageW(&msg) };
                    }
                    unsafe {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                        drop(Box::from_raw(raw_cb as *mut c_void as *mut CallbackBox));
                    }
                })?;

            match ready_rx.recv() {
                Ok(Ok(hwnd)) => Ok(Self {
                    hwnd,
                    handle: Some(handle),
                }),
                Ok(Err(e)) => {
                    tracing::error!(error = %e, "clipboard monitor failed to start");
                    let _ = handle.join();
                    Err(e)
                }
                Err(_) => {
                    tracing::error!("clipboard monitor thread exited before startup");
                    let _ = handle.join();
                    Err(anyhow::anyhow!(
                        "clipboard monitor thread exited before startup"
                    ))
                }
            }
        }
    }

    impl Drop for ClipboardMonitor {
        fn drop(&mut self) {
            if self.hwnd != 0 {
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(self.hwnd as *mut _)),
                        WM_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
            }
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }
}

/// Adaptive macOS `NSPasteboard.changeCount` poll interval based on idle duration
/// since the last clipboard change, balancing responsiveness with battery life.
#[allow(dead_code)]
pub(crate) fn macos_poll_interval_for_idle(idle: std::time::Duration) -> std::time::Duration {
    if idle < std::time::Duration::from_secs(30) {
        std::time::Duration::from_millis(400)
    } else if idle < std::time::Duration::from_secs(120) {
        std::time::Duration::from_millis(750)
    } else {
        std::time::Duration::from_millis(1_200)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::JoinHandle;
    use std::time::Instant;

    use super::{ClipboardCaptured, is_internal_clipboard_change};

    pub(super) fn read_clipboard_for_history(save_images: bool) -> Option<ClipboardCaptured> {
        crate::capture::clipboard::read_for_history(save_images)
    }

    pub struct ClipboardMonitor {
        stop: Arc<(Mutex<bool>, Condvar)>,
        handle: Option<JoinHandle<()>>,
    }

    impl ClipboardMonitor {
        pub fn start<F: Fn() + Send + 'static>(on_change: F) -> anyhow::Result<Self> {
            let stop = Arc::new((Mutex::new(false), Condvar::new()));
            let stop_bg = Arc::clone(&stop);
            let handle = std::thread::Builder::new()
                .name("mioclip-clip-mon".into())
                .stack_size(256 * 1024)
                .spawn(move || {
                    let mut last_seq = crate::capture::clipboard::change_count();
                    let mut last_change = Instant::now();
                    let (lock, cv) = &*stop_bg;
                    let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while !*stopped {
                        let wait = super::macos_poll_interval_for_idle(last_change.elapsed());
                        let (guard, _) = cv
                            .wait_timeout(stopped, wait)
                            .unwrap_or_else(|e| e.into_inner());
                        stopped = guard;
                        if *stopped {
                            break;
                        }
                        let seq = crate::capture::clipboard::change_count();
                        if seq != last_seq {
                            last_seq = seq;
                            last_change = Instant::now();
                            if !is_internal_clipboard_change(seq) {
                                drop(stopped);
                                on_change();
                                stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                            }
                        }
                    }
                })?;
            Ok(Self {
                stop,
                handle: Some(handle),
            })
        }
    }

    impl Drop for ClipboardMonitor {
        fn drop(&mut self) {
            let (lock, cv) = &*self.stop;
            if let Ok(mut stopped) = lock.lock() {
                *stopped = true;
                cv.notify_all();
            }
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::io::{BufRead as _, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::JoinHandle;
    use std::time::Instant;

    use super::{ClipboardCaptured, is_internal_clipboard_change};

    pub(super) fn read_clipboard_for_history(save_images: bool) -> Option<ClipboardCaptured> {
        crate::capture::clipboard::read_for_history(save_images)
    }

    pub struct ClipboardMonitor {
        stop: Arc<(Mutex<bool>, Condvar)>,
        wl_child: Arc<Mutex<Option<Child>>>,
        handle: Option<JoinHandle<()>>,
        wl_handle: Option<JoinHandle<()>>,
    }

    impl ClipboardMonitor {
        pub fn start<F: Fn() + Send + 'static>(on_change: F) -> anyhow::Result<Self> {
            crate::capture::clipboard::ensure_selection_watcher();
            let stop = Arc::new((Mutex::new(false), Condvar::new()));
            let wl_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));

            let wl_handle = if crate::linux::is_wayland_session() {
                match Command::new("wl-paste")
                    .args(["--watch", "echo", "changed"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    Ok(mut child) => {
                        let stdout = child.stdout.take();
                        if let Ok(mut guard) = wl_child.lock() {
                            *guard = Some(child);
                        }
                        stdout.and_then(|out| {
                            let stop_wl = Arc::clone(&stop);
                            std::thread::Builder::new()
                                .name("mioclip-wl-clip-mon".into())
                                .stack_size(128 * 1024)
                                .spawn(move || {
                                    let reader = BufReader::new(out);
                                    for line in reader.lines() {
                                        if line.is_err() {
                                            break;
                                        }
                                        let (lock, cv) = &*stop_wl;
                                        if lock.lock().map(|g| *g).unwrap_or(true) {
                                            break;
                                        }
                                        crate::capture::clipboard::bump_clipboard_seq();
                                        cv.notify_all();
                                    }
                                })
                                .ok()
                        })
                    }
                    Err(_) => {
                        tracing::debug!(
                            "wl-paste unavailable for Linux clipboard history watcher; relying on XFixes"
                        );
                        None
                    }
                }
            } else {
                None
            };

            let stop_bg = Arc::clone(&stop);
            let handle = std::thread::Builder::new()
                .name("mioclip-clip-mon".into())
                .stack_size(256 * 1024)
                .spawn(move || {
                    let mut last_seq = crate::capture::clipboard::change_count();
                    let mut last_change = Instant::now();
                    let (lock, cv) = &*stop_bg;
                    let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while !*stopped {
                        let wait = super::macos_poll_interval_for_idle(last_change.elapsed());
                        let (guard, _) = cv
                            .wait_timeout(stopped, wait)
                            .unwrap_or_else(|e| e.into_inner());
                        stopped = guard;
                        if *stopped {
                            break;
                        }
                        let seq = crate::capture::clipboard::change_count();
                        if seq != last_seq {
                            last_seq = seq;
                            last_change = Instant::now();
                            if !is_internal_clipboard_change(seq) {
                                drop(stopped);
                                on_change();
                                stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
                            }
                        }
                    }
                })?;

            Ok(Self {
                stop,
                wl_child,
                handle: Some(handle),
                wl_handle,
            })
        }
    }

    impl Drop for ClipboardMonitor {
        fn drop(&mut self) {
            let (lock, cv) = &*self.stop;
            if let Ok(mut stopped) = lock.lock() {
                *stopped = true;
                cv.notify_all();
            }
            if let Ok(mut guard) = self.wl_child.lock()
                && let Some(mut child) = guard.take()
            {
                let _ = child.kill();
                let _ = child.wait();
            }
            if let Some(h) = self.wl_handle.take() {
                let _ = h.join();
            }
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod platform {
    use super::ClipboardCaptured;

    pub(super) fn read_clipboard_for_history(_save_images: bool) -> Option<ClipboardCaptured> {
        None
    }

    pub struct ClipboardMonitor;

    impl ClipboardMonitor {
        pub fn start<F: Fn() + Send + 'static>(_on_change: F) -> anyhow::Result<Self> {
            Ok(Self)
        }
    }
}

pub use platform::ClipboardMonitor;

/// Reads the current system clipboard content (respecting privacy exclusions) for history storage.
pub fn read_clipboard_for_history(save_images: bool) -> Option<ClipboardCaptured> {
    platform::read_clipboard_for_history(save_images)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_clipboard_guard_suppresses_while_active() {
        let guard = begin_internal_write();
        assert!(is_internal_clipboard_change(0));
        assert!(is_internal_clipboard_change(12345));
        drop(guard);
        let diff_seq = clipboard_sequence_now().wrapping_add(999).max(1);
        assert!(!is_internal_clipboard_change(diff_seq));
    }

    #[test]
    fn decode_cf_dib_round_trips_32bit_and_24bit() {
        // 1. 32-bit bottom-up via Windows build_cf_dib format
        let w = 2u32;
        let h = 2u32;
        let mut dib32 = Vec::new();
        dib32.extend_from_slice(&40u32.to_le_bytes()); // biSize
        dib32.extend_from_slice(&(w as i32).to_le_bytes());
        dib32.extend_from_slice(&(h as i32).to_le_bytes()); // bottom-up
        dib32.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
        dib32.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
        dib32.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
        dib32.extend_from_slice(&(w * h * 4).to_le_bytes());
        dib32.extend_from_slice(&[0u8; 16]);
        // Bottom row: green, blue (alpha=0 to verify GDI all-zero-alpha fixup)
        dib32.extend_from_slice(&[0, 255, 0, 0, 255, 0, 0, 0]);
        // Top row: red, white
        dib32.extend_from_slice(&[0, 0, 255, 0, 255, 255, 255, 0]);
        let (rgba32, dw, dh) = decode_cf_dib_to_rgba(&dib32).expect("decode 32-bit DIB");
        assert_eq!((dw, dh), (2, 2));
        assert_eq!(
            rgba32,
            vec![
                255, 0, 0, 255, 255, 255, 255, 255, // top
                0, 255, 0, 255, 0, 0, 255, 255, // bottom
            ]
        );

        // 2. 24-bit top-down with row stride padding (width=1 -> stride=4)
        let mut dib24 = Vec::new();
        dib24.extend_from_slice(&40u32.to_le_bytes());
        dib24.extend_from_slice(&1i32.to_le_bytes());
        dib24.extend_from_slice(&(-2i32).to_le_bytes()); // top-down
        dib24.extend_from_slice(&1u16.to_le_bytes());
        dib24.extend_from_slice(&24u16.to_le_bytes());
        dib24.extend_from_slice(&0u32.to_le_bytes());
        dib24.extend_from_slice(&8u32.to_le_bytes());
        dib24.extend_from_slice(&[0u8; 16]);
        // Row 0: BGR=(10, 20, 30) + 1 padding byte
        dib24.extend_from_slice(&[10, 20, 30, 0]);
        // Row 1: BGR=(40, 50, 60) + 1 padding byte
        dib24.extend_from_slice(&[40, 50, 60, 0]);
        let (rgba24, w24, h24) = decode_cf_dib_to_rgba(&dib24).expect("decode 24-bit DIB");
        assert_eq!((w24, h24), (1, 2));
        assert_eq!(rgba24, vec![30, 20, 10, 255, 60, 50, 40, 255]);

        // 3. Reject malformed / oversized DIBs
        assert!(decode_cf_dib_to_rgba(&[0u8; 10]).is_none());
        let mut bad = dib32.clone();
        bad[4..8].copy_from_slice(&(10_000i32).to_le_bytes());
        assert!(decode_cf_dib_to_rgba(&bad).is_none());
    }

    #[test]
    fn macos_poll_interval_backs_off_when_idle() {
        use std::time::Duration;
        assert_eq!(
            macos_poll_interval_for_idle(Duration::from_secs(0)),
            Duration::from_millis(400)
        );
        assert_eq!(
            macos_poll_interval_for_idle(Duration::from_secs(29)),
            Duration::from_millis(400)
        );
        assert_eq!(
            macos_poll_interval_for_idle(Duration::from_secs(30)),
            Duration::from_millis(750)
        );
        assert_eq!(
            macos_poll_interval_for_idle(Duration::from_secs(119)),
            Duration::from_millis(750)
        );
        assert_eq!(
            macos_poll_interval_for_idle(Duration::from_secs(120)),
            Duration::from_millis(1_200)
        );
    }
}
