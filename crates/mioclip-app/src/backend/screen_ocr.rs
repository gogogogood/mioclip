//! Cross-platform interactive region screenshot capture and OS-native offline OCR.
//!
//! - **Windows**: borderless Win32 virtual-screen overlay (double-buffered, dimmed backdrop,
//!   crisp selection border + dimensions badge) and WinRT `Windows.Media.Ocr`.
//! - **macOS**: `/usr/sbin/screencapture -i -x` and Apple `Vision` (`VNRecognizeTextRequest`).
//! - **Linux**: graceful unsupported errors so all targets compile cleanly.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use mioclip_exec::{ClipboardImageInfo, OcrResult};

const MAX_OCR_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
static CAPTURE_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct CaptureGuard;
impl Drop for CaptureGuard {
    fn drop(&mut self) {
        CAPTURE_IN_FLIGHT.store(false, Ordering::Release);
    }
}

fn acquire_capture_guard() -> Result<CaptureGuard, String> {
    CAPTURE_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map(|_| CaptureGuard)
        .map_err(|_| "another screen capture is already active".to_owned())
}

#[cfg(any(windows, target_os = "macos"))]
fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(any(windows, test))]
fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x303F | 0x3040..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF
    )
}

/// Removes spurious ASCII spaces inserted by Windows WinRT OCR between adjacent CJK characters
/// while preserving spaces around Latin/numeric tokens and keeping newlines intact.
#[cfg(any(windows, test))]
pub(crate) fn clean_cjk_ocr_spaces(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == ' '
            && let Some(prev) = out.chars().next_back()
            && is_cjk_char(prev)
        {
            let mut j = i;
            while j < chars.len() && chars[j] == ' ' {
                j += 1;
            }
            if j < chars.len() && is_cjk_char(chars[j]) {
                i = j;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

/// Preprocesses screenshots for Windows WinRT OCR: auto-inverts dark backgrounds with a gentle
/// contrast boost and 2× upscales small images (clamped to 4096 px) before PNG encoding.
#[cfg(any(windows, test))]
pub(crate) fn preprocess_image_for_winrt_ocr(raw: &[u8]) -> Result<Vec<u8>, String> {
    use image::ImageEncoder as _;

    let img =
        image::load_from_memory(raw).map_err(|e| format!("failed to decode image for OCR: {e}"))?;
    let mut rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    if w == 0 || h == 0 {
        return Err("OCR image has zero dimension".into());
    }

    let pixel_count = (w as usize).saturating_mul(h as usize);
    let mut luma_sum: f64 = 0.0;
    for px in rgb.pixels() {
        luma_sum += 0.299 * f64::from(px[0]) + 0.587 * f64::from(px[1]) + 0.114 * f64::from(px[2]);
    }
    let avg_luma = luma_sum / (pixel_count.max(1) as f64);
    if avg_luma < 128.0 {
        for ch in rgb.as_mut() {
            let inv = 255.0 - f32::from(*ch);
            *ch = ((inv - 128.0) * 1.15 + 128.0).clamp(0.0, 255.0) as u8;
        }
    }

    let final_rgb = if w.max(h) < 2200 {
        let nw = (w.saturating_mul(2)).min(4096);
        let nh = (h.saturating_mul(2)).min(4096);
        image::imageops::resize(&rgb, nw, nh, image::imageops::FilterType::CatmullRom)
    } else {
        rgb
    };

    let (fw, fh) = final_rgb.dimensions();
    let mut buf = Vec::new();
    image::codecs::png::PngEncoder::new(&mut buf)
        .write_image(final_rgb.as_raw(), fw, fh, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("failed to encode preprocessed PNG for OCR: {e}"))?;
    Ok(buf)
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::fs;
    use std::path::Path;
    use std::sync::OnceLock;

    use image::ImageEncoder as _;
    use mioclip_exec::{ClipboardImageInfo, OcrLine, OcrResult};
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapDecoder, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
    use windows::Win32::Foundation::{
        COLORREF, HWND, LPARAM, LRESULT, RECT, S_FALSE, S_OK, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
        CreatePen, CreateSolidBrush, DIB_RGB_COLORS, DeleteDC, DeleteObject, FillRect, GetDC,
        GetStockObject, HBITMAP, HDC, HGDIOBJ, HOLLOW_BRUSH, InvalidateRect, PAINTSTRUCT, PS_SOLID,
        Rectangle, ReleaseDC, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        TextOutW,
    };
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows, GW_HWNDPREV,
        GWLP_USERDATA, GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindow,
        GetWindowLongPtrW, GetWindowThreadProcessId, HWND_BOTTOM, IDC_CROSS, IsIconic, IsWindow,
        IsWindowVisible, LoadCursorW, MSG, PostQuitMessage, RegisterClassW, SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOW, SW_SHOWNA,
        SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
        SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync,
        TranslateMessage, WM_CAPTURECHANGED, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WNDCLASSW,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };
    use windows::core::{BOOL, HSTRING, w};

    use super::{MAX_OCR_IMAGE_BYTES, now_millis};

    const VK_ESCAPE_CODE: usize = 0x1B;

    fn create_dib_top_down(hdc: HDC, w: i32, h: i32) -> Option<(HBITMAP, *mut u8)> {
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbm =
            unsafe { CreateDIBSection(Some(hdc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
        if bits.is_null() {
            let _ = unsafe { DeleteObject(HGDIOBJ(hbm.0)) };
            return None;
        }
        Some((hbm, bits.cast::<u8>()))
    }

    struct OverlayState {
        width: i32,
        height: i32,
        orig_bgra: Vec<u8>,
        dim_bgra: Vec<u8>,
        dragging: bool,
        start_x: i32,
        start_y: i32,
        cur_x: i32,
        cur_y: i32,
        selected: Option<(i32, i32, i32, i32)>,
        cancelled: bool,
    }

    impl OverlayState {
        fn sel_rect(&self) -> Option<(i32, i32, i32, i32)> {
            if !self.dragging {
                return None;
            }
            let x0 = self.start_x.min(self.cur_x).clamp(0, self.width);
            let y0 = self.start_y.min(self.cur_y).clamp(0, self.height);
            let x1 = self.start_x.max(self.cur_x).clamp(0, self.width);
            let y1 = self.start_y.max(self.cur_y).clamp(0, self.height);
            Some((x0, y0, x1, y1))
        }
    }

    fn loword_i32(lp: LPARAM) -> i32 {
        (lp.0 & 0xffff) as i16 as i32
    }

    fn hiword_i32(lp: LPARAM) -> i32 {
        ((lp.0 >> 16) & 0xffff) as i16 as i32
    }

    unsafe fn paint_overlay(hwnd: HWND, state: &OverlayState) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = unsafe { windows::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps) };
        if hdc.is_invalid() {
            return;
        }

        let w = state.width;
        let h = state.height;
        let mem_dc = unsafe { CreateCompatibleDC(Some(hdc)) };
        if let Some((frame_bm, frame_ptr)) = create_dib_top_down(mem_dc, w, h) {
            let old_bm = unsafe { SelectObject(mem_dc, HGDIOBJ(frame_bm.0)) };
            let total_bytes = (w as usize) * (h as usize) * 4;
            // SAFETY: frame_ptr is valid for w * h * 4 bytes.
            let frame = unsafe { std::slice::from_raw_parts_mut(frame_ptr, total_bytes) };
            frame.copy_from_slice(&state.dim_bgra);

            if let Some((x0, y0, x1, y1)) = state.sel_rect()
                && x1 > x0
                && y1 > y0
            {
                let stride = (w as usize) * 4;
                for y in y0 as usize..y1 as usize {
                    let row_start = y * stride + (x0 as usize) * 4;
                    let row_end = y * stride + (x1 as usize) * 4;
                    frame[row_start..row_end].copy_from_slice(&state.orig_bgra[row_start..row_end]);
                }

                let pen = unsafe { CreatePen(PS_SOLID, 2, COLORREF(0x00FF_7A00)) };
                let old_pen = unsafe { SelectObject(mem_dc, HGDIOBJ(pen.0)) };
                let hollow = unsafe { GetStockObject(HOLLOW_BRUSH) };
                let old_brush = unsafe { SelectObject(mem_dc, hollow) };
                let _ = unsafe { Rectangle(mem_dc, x0, y0, x1, y1) };
                let _ = unsafe { SelectObject(mem_dc, old_brush) };
                let _ = unsafe { SelectObject(mem_dc, old_pen) };
                let _ = unsafe { DeleteObject(HGDIOBJ(pen.0)) };

                let label = format!("{} × {}", x1 - x0, y1 - y0);
                let wide: Vec<u16> = label.encode_utf16().collect();
                let badge_w = (label.len() as i32 * 8 + 14).max(64);
                let badge_h = 22;
                let bx = x0.clamp(0, (w - badge_w).max(0));
                let by = if y0 >= badge_h + 6 {
                    y0 - badge_h - 6
                } else {
                    y0 + 6
                };
                let badge_rect = RECT {
                    left: bx,
                    top: by,
                    right: bx + badge_w,
                    bottom: by + badge_h,
                };
                let bg = unsafe { CreateSolidBrush(COLORREF(0x0024_2424)) };
                let _ = unsafe { FillRect(mem_dc, &badge_rect, bg) };
                let _ = unsafe { DeleteObject(HGDIOBJ(bg.0)) };
                let _ = unsafe { SetBkMode(mem_dc, TRANSPARENT) };
                let _ = unsafe { SetTextColor(mem_dc, COLORREF(0x00FF_FFFF)) };
                let _ = unsafe { TextOutW(mem_dc, bx + 7, by + 3, &wide) };
            }

            let _ = unsafe { BitBlt(hdc, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY) };
            let _ = unsafe { SelectObject(mem_dc, old_bm) };
            let _ = unsafe { DeleteObject(HGDIOBJ(frame_bm.0)) };
        }
        let _ = unsafe { DeleteDC(mem_dc) };
        let _ = unsafe { windows::Win32::Graphics::Gdi::EndPaint(hwnd, &ps) };
    }

    unsafe extern "system" fn overlay_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OverlayState;
        if ptr.is_null() {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let state = unsafe { &mut *ptr };
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                unsafe { paint_overlay(hwnd, state) };
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                state.dragging = true;
                let x = loword_i32(lparam);
                let y = hiword_i32(lparam);
                state.start_x = x;
                state.start_y = y;
                state.cur_x = x;
                state.cur_y = y;
                unsafe { SetCapture(hwnd) };
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if state.dragging {
                    state.cur_x = loword_i32(lparam);
                    state.cur_y = hiword_i32(lparam);
                    let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if state.dragging {
                    state.cur_x = loword_i32(lparam);
                    state.cur_y = hiword_i32(lparam);
                    if let Some((x0, y0, x1, y1)) = state.sel_rect()
                        && (x1 - x0) >= 4
                        && (y1 - y0) >= 4
                    {
                        state.selected = Some((x0, y0, x1, y1));
                    } else {
                        state.cancelled = true;
                    }
                    state.dragging = false;
                    let _ = unsafe { ReleaseCapture() };
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                state.cancelled = true;
                state.dragging = false;
                let _ = unsafe { ReleaseCapture() };
                let _ = unsafe { DestroyWindow(hwnd) };
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE_CODE {
                    state.cancelled = true;
                    state.dragging = false;
                    let _ = unsafe { ReleaseCapture() };
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if state.dragging && state.selected.is_none() {
                    state.cancelled = true;
                    state.dragging = false;
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                state.cancelled = true;
                let _ = unsafe { DestroyWindow(hwnd) };
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    struct HiddenOwnWindow {
        hwnd: HWND,
        /// Nearest visible external top-level window directly above `hwnd` in Z-order before hiding.
        /// `None` means `hwnd` had no visible external window above it (i.e., it was already on top).
        insert_after: Option<HWND>,
    }

    struct OwnWindowsHideGuard {
        hidden: Vec<HiddenOwnWindow>,
        prev_foreground: Option<HWND>,
    }

    impl OwnWindowsHideGuard {
        fn find_external_prev(hwnd: HWND, own_pid: u32) -> Option<HWND> {
            let mut cur = hwnd;
            for _ in 0..256 {
                let Ok(prev) = (unsafe { GetWindow(cur, GW_HWNDPREV) }) else {
                    return None;
                };
                if prev.0.is_null() {
                    return None;
                }
                let mut prev_pid: u32 = 0;
                unsafe { GetWindowThreadProcessId(prev, Some(&mut prev_pid)) };
                if prev_pid != own_pid
                    && unsafe { IsWindowVisible(prev) }.as_bool()
                    && !unsafe { IsIconic(prev) }.as_bool()
                {
                    return Some(prev);
                }
                cur = prev;
            }
            None
        }

        fn hide_all() -> Self {
            struct EnumCtx {
                pid: u32,
                hidden: Vec<HiddenOwnWindow>,
            }
            unsafe extern "system" fn collect_own_visible_windows(
                hwnd: HWND,
                lparam: LPARAM,
            ) -> BOOL {
                let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx) };
                let mut win_pid: u32 = 0;
                unsafe { GetWindowThreadProcessId(hwnd, Some(&mut win_pid)) };
                if win_pid == ctx.pid
                    && unsafe { IsWindowVisible(hwnd) }.as_bool()
                    && !unsafe { IsIconic(hwnd) }.as_bool()
                {
                    let insert_after = OwnWindowsHideGuard::find_external_prev(hwnd, ctx.pid);
                    ctx.hidden.push(HiddenOwnWindow { hwnd, insert_after });
                }
                BOOL(1)
            }

            let own_pid = std::process::id();
            let fg = unsafe { GetForegroundWindow() };
            let prev_foreground = if !fg.0.is_null() && !unsafe { IsIconic(fg) }.as_bool() {
                let mut fg_pid: u32 = 0;
                unsafe { GetWindowThreadProcessId(fg, Some(&mut fg_pid)) };
                (fg_pid != own_pid).then_some(fg)
            } else {
                None
            };

            let mut ctx = EnumCtx {
                pid: own_pid,
                hidden: Vec::new(),
            };
            let _ = unsafe {
                EnumWindows(
                    Some(collect_own_visible_windows),
                    LPARAM((&mut ctx as *mut EnumCtx) as isize),
                )
            };
            for item in &ctx.hidden {
                let _ = unsafe { ShowWindowAsync(item.hwnd, SW_HIDE) };
            }
            // Give hidden windows and any just-closed Tools Bar time to composite out of DWM.
            std::thread::sleep(std::time::Duration::from_millis(80));
            Self {
                hidden: ctx.hidden,
                prev_foreground,
            }
        }
    }

    impl Drop for OwnWindowsHideGuard {
        fn drop(&mut self) {
            if let Some(fg) = self.prev_foreground
                && unsafe { IsWindow(Some(fg)) }.as_bool()
                && !unsafe { IsIconic(fg) }.as_bool()
            {
                let _ = unsafe { SetForegroundWindow(fg) };
            }
            for item in self.hidden.iter().rev() {
                if let Some(anchor) = item.insert_after {
                    let target_anchor = if unsafe { IsWindow(Some(anchor)) }.as_bool() {
                        anchor
                    } else {
                        HWND_BOTTOM
                    };
                    let _ = unsafe {
                        SetWindowPos(
                            item.hwnd,
                            Some(target_anchor),
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE
                                | SWP_NOSIZE
                                | SWP_NOACTIVATE
                                | SWP_SHOWWINDOW
                                | SWP_ASYNCWINDOWPOS,
                        )
                    };
                } else {
                    let _ = unsafe { ShowWindowAsync(item.hwnd, SW_SHOWNA) };
                }
            }
        }
    }

    pub(super) fn capture_screen_region(
        dest_dir: &Path,
    ) -> Result<Option<ClipboardImageInfo>, String> {
        let _hide_guard = OwnWindowsHideGuard::hide_all();

        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        if vw <= 0 || vh <= 0 {
            return Err("invalid virtual screen dimensions".into());
        }

        let screen_dc = unsafe { GetDC(None) };
        if screen_dc.is_invalid() {
            return Err("failed to acquire screen DC".into());
        }
        let mem_dc = unsafe { CreateCompatibleDC(Some(screen_dc)) };
        let dib = create_dib_top_down(mem_dc, vw, vh);
        let Some((hbm, bits_ptr)) = dib else {
            let _ = unsafe { DeleteDC(mem_dc) };
            let _ = unsafe { ReleaseDC(None, screen_dc) };
            return Err("failed to create screen capture bitmap".into());
        };
        let old_bm = unsafe { SelectObject(mem_dc, HGDIOBJ(hbm.0)) };
        let blt_ok =
            unsafe { BitBlt(mem_dc, 0, 0, vw, vh, Some(screen_dc), vx, vy, SRCCOPY) }.is_ok();
        let total_bytes = (vw as usize) * (vh as usize) * 4;
        let orig_bgra = if blt_ok {
            unsafe { std::slice::from_raw_parts(bits_ptr, total_bytes) }.to_vec()
        } else {
            Vec::new()
        };
        let _ = unsafe { SelectObject(mem_dc, old_bm) };
        let _ = unsafe { DeleteObject(HGDIOBJ(hbm.0)) };
        let _ = unsafe { DeleteDC(mem_dc) };
        let _ = unsafe { ReleaseDC(None, screen_dc) };
        if !blt_ok || orig_bgra.is_empty() {
            return Err("screen BitBlt capture failed".into());
        }

        let mut dim_bgra = orig_bgra.clone();
        for px in dim_bgra.as_chunks_mut::<4>().0 {
            px[0] /= 2;
            px[1] /= 2;
            px[2] /= 2;
            px[3] = 255;
        }

        static CLASS_INIT: OnceLock<Result<(), String>> = OnceLock::new();
        let class_name = w!("MioClipScreenCaptureOverlay");
        let reg = CLASS_INIT.get_or_init(|| {
            let cursor = unsafe { LoadCursorW(None, IDC_CROSS) }.unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(overlay_wnd_proc),
                lpszClassName: class_name,
                hCursor: cursor,
                ..Default::default()
            };
            let atom = unsafe { RegisterClassW(&wc) };
            if atom == 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() != Some(1410) {
                    return Err(format!("RegisterClassW failed: {err}"));
                }
            }
            Ok(())
        });
        if let Err(e) = reg {
            return Err(e.clone());
        }

        let mut state = Box::new(OverlayState {
            width: vw,
            height: vh,
            orig_bgra,
            dim_bgra,
            dragging: false,
            start_x: 0,
            start_y: 0,
            cur_x: 0,
            cur_y: 0,
            selected: None,
            cancelled: false,
        });
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class_name,
                w!("MioClip Capture"),
                WS_POPUP | WS_VISIBLE,
                vx,
                vy,
                vw,
                vh,
                None,
                None,
                None,
                None,
            )
        }
        .map_err(|e| format!("failed to create capture overlay: {e}"))?;

        let state_ptr: *mut OverlayState = &mut *state;
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize) };
        let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };
        let _ = unsafe { SetForegroundWindow(hwnd) };
        let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            let _ = unsafe { TranslateMessage(&msg) };
            unsafe { DispatchMessageW(&msg) };
        }

        let Some((x0, y0, x1, y1)) = state.selected else {
            return Ok(None);
        };
        if state.cancelled {
            return Ok(None);
        }

        let crop_w = (x1 - x0) as u32;
        let crop_h = (y1 - y0) as u32;
        let mut rgba = Vec::with_capacity((crop_w as usize) * (crop_h as usize) * 4);
        let stride = (vw as usize) * 4;
        for y in y0 as usize..y1 as usize {
            for x in x0 as usize..x1 as usize {
                let off = y * stride + x * 4;
                rgba.push(state.orig_bgra[off + 2]);
                rgba.push(state.orig_bgra[off + 1]);
                rgba.push(state.orig_bgra[off]);
                rgba.push(255);
            }
        }

        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&rgba, crop_w, crop_h, image::ExtendedColorType::Rgba8)
            .map_err(|e| format!("failed to encode screenshot PNG: {e}"))?;

        fs::create_dir_all(dest_dir)
            .map_err(|e| format!("failed to create screenshot directory: {e}"))?;
        let out_path = dest_dir.join(format!("cap_{}.png", now_millis()));
        let tmp_path = out_path.with_extension("tmp");
        fs::write(&tmp_path, &png).map_err(|e| format!("failed to write screenshot: {e}"))?;
        if let Err(e) = fs::rename(&tmp_path, &out_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("failed to finalize screenshot: {e}"));
        }

        Ok(Some(ClipboardImageInfo {
            path: out_path.to_string_lossy().into_owned(),
            width: crop_w,
            height: crop_h,
            bytes: png.len() as u64,
        }))
    }

    struct ComInitGuard(bool);
    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn normalize_image_bytes_for_winrt(raw: &[u8]) -> Result<Vec<u8>, String> {
        super::preprocess_image_for_winrt_ocr(raw)
    }

    pub(super) fn recognize_ocr(
        image_path: &Path,
        language: Option<&str>,
    ) -> Result<OcrResult, String> {
        let meta = fs::metadata(image_path).map_err(|e| format!("failed to stat image: {e}"))?;
        if !meta.is_file() {
            return Err("OCR target is not a regular file".into());
        }
        if meta.len() == 0 || meta.len() > MAX_OCR_IMAGE_BYTES {
            return Err(format!(
                "OCR image size out of range (max {MAX_OCR_IMAGE_BYTES} bytes)"
            ));
        }
        let raw = fs::read(image_path).map_err(|e| format!("failed to read image: {e}"))?;
        let bytes = normalize_image_bytes_for_winrt(&raw)?;

        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let _com_guard = ComInitGuard(hr == S_OK || hr == S_FALSE);

        let stream = InMemoryRandomAccessStream::new()
            .map_err(|e| format!("failed to create WinRT stream: {e}"))?;
        let writer = DataWriter::CreateDataWriter(&stream)
            .map_err(|e| format!("failed to create DataWriter: {e}"))?;
        writer
            .WriteBytes(&bytes)
            .map_err(|e| format!("failed to buffer OCR image bytes: {e}"))?;
        writer
            .StoreAsync()
            .map_err(|e| format!("DataWriter::StoreAsync failed: {e}"))?
            .join()
            .map_err(|e| format!("DataWriter::StoreAsync join failed: {e}"))?;
        writer
            .DetachStream()
            .map_err(|e| format!("DataWriter::DetachStream failed: {e}"))?;
        stream
            .Seek(0)
            .map_err(|e| format!("InMemoryRandomAccessStream::Seek failed: {e}"))?;

        let decoder = BitmapDecoder::CreateAsync(&stream)
            .map_err(|e| format!("BitmapDecoder::CreateAsync failed: {e}"))?
            .join()
            .map_err(|e| format!("BitmapDecoder decode failed: {e}"))?;
        let bitmap: SoftwareBitmap = decoder
            .GetSoftwareBitmapAsync()
            .map_err(|e| format!("GetSoftwareBitmapAsync failed: {e}"))?
            .join()
            .map_err(|e| format!("GetSoftwareBitmapAsync join failed: {e}"))?;

        let engine = language
            .and_then(|tag| Language::CreateLanguage(&HSTRING::from(tag)).ok())
            .and_then(|lang| OcrEngine::TryCreateFromLanguage(&lang).ok())
            .or_else(|| OcrEngine::TryCreateFromUserProfileLanguages().ok())
            .ok_or_else(|| {
                "Windows OCR engine unavailable for the requested or system language".to_owned()
            })?;

        let active_lang = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|h| h.to_string_lossy())
            .unwrap_or_default();

        let result = engine
            .RecognizeAsync(&bitmap)
            .map_err(|e| format!("OcrEngine::RecognizeAsync failed: {e}"))?
            .join()
            .map_err(|e| format!("OcrEngine recognition failed: {e}"))?;

        let mut lines = Vec::new();
        if let Ok(win_lines) = result.Lines() {
            for line in win_lines {
                if let Ok(txt) = line.Text() {
                    let s = super::clean_cjk_ocr_spaces(&txt.to_string_lossy());
                    if !s.is_empty() {
                        lines.push(OcrLine { text: s });
                    }
                }
            }
        }
        let text = if !lines.is_empty() {
            lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            super::clean_cjk_ocr_spaces(
                &result
                    .Text()
                    .map(|h| h.to_string_lossy())
                    .unwrap_or_default(),
            )
        };

        Ok(OcrResult {
            text,
            lines,
            language: active_lang,
        })
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::CString;
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use std::ptr;

    use mioclip_exec::{ClipboardImageInfo, OcrLine, OcrResult};
    use objc2::msg_send;
    use objc2::rc::autoreleasepool;
    use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};

    use super::{MAX_OCR_IMAGE_BYTES, now_millis};

    #[link(name = "Vision", kind = "framework")]
    unsafe extern "C" {}

    fn ns_string(s: &str) -> *mut AnyObject {
        let Some(cls) = AnyClass::get(c"NSString") else {
            return ptr::null_mut();
        };
        let Ok(cstr) = CString::new(s) else {
            return ptr::null_mut();
        };
        unsafe { msg_send![cls, stringWithUTF8String: cstr.as_ptr()] }
    }

    fn ns_to_string(obj: *mut AnyObject) -> Option<String> {
        if obj.is_null() {
            return None;
        }
        let ptr_c: *const std::ffi::c_char = unsafe { msg_send![obj, UTF8String] };
        if ptr_c.is_null() {
            return None;
        }
        Some(
            unsafe { std::ffi::CStr::from_ptr(ptr_c) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    pub(super) fn capture_screen_region(
        dest_dir: &Path,
    ) -> Result<Option<ClipboardImageInfo>, String> {
        // Give any just-closed Tools Bar or result window time to fade out before capture.
        std::thread::sleep(std::time::Duration::from_millis(80));
        fs::create_dir_all(dest_dir)
            .map_err(|e| format!("failed to create screenshot directory: {e}"))?;
        let out_path = dest_dir.join(format!("cap_{}.png", now_millis()));
        let status = Command::new("/usr/sbin/screencapture")
            .args(["-i", "-x"])
            .arg(&out_path)
            .status()
            .map_err(|e| format!("failed to run screencapture: {e}"))?;
        if !status.success() || !out_path.is_file() {
            let _ = fs::remove_file(&out_path);
            return Ok(None);
        }
        let meta =
            fs::metadata(&out_path).map_err(|e| format!("failed to stat screenshot: {e}"))?;
        if meta.len() == 0 {
            let _ = fs::remove_file(&out_path);
            return Ok(None);
        }
        let (width, height) = image::image_dimensions(&out_path)
            .map_err(|e| format!("failed to read screenshot dimensions: {e}"))?;
        Ok(Some(ClipboardImageInfo {
            path: out_path.to_string_lossy().into_owned(),
            width,
            height,
            bytes: meta.len(),
        }))
    }

    pub(super) fn recognize_ocr(
        image_path: &Path,
        language: Option<&str>,
    ) -> Result<OcrResult, String> {
        let meta = fs::metadata(image_path).map_err(|e| format!("failed to stat image: {e}"))?;
        if !meta.is_file() {
            return Err("OCR target is not a regular file".into());
        }
        if meta.len() == 0 || meta.len() > MAX_OCR_IMAGE_BYTES {
            return Err(format!(
                "OCR image size out of range (max {MAX_OCR_IMAGE_BYTES} bytes)"
            ));
        }
        let path_str = image_path
            .to_str()
            .ok_or_else(|| "invalid UTF-8 image path".to_owned())?;

        autoreleasepool(|_| {
            let url_cls = AnyClass::get(c"NSURL").ok_or("NSURL unavailable")?;
            let dict_cls = AnyClass::get(c"NSDictionary").ok_or("NSDictionary unavailable")?;
            let arr_cls = AnyClass::get(c"NSArray").ok_or("NSArray unavailable")?;
            let handler_cls = AnyClass::get(c"VNImageRequestHandler")
                .ok_or("Vision framework VNImageRequestHandler unavailable")?;
            let req_cls = AnyClass::get(c"VNRecognizeTextRequest")
                .ok_or("Vision framework VNRecognizeTextRequest unavailable")?;

            let ns_path = ns_string(path_str);
            if ns_path.is_null() {
                return Err("failed to create NSString path".into());
            }
            let url: *mut AnyObject = unsafe { msg_send![url_cls, fileURLWithPath: ns_path] };
            let empty_dict: *mut AnyObject = unsafe { msg_send![dict_cls, dictionary] };
            if url.is_null() || empty_dict.is_null() {
                return Err("failed to initialize Vision inputs".into());
            }

            let raw_req: *mut AnyObject = unsafe { msg_send![req_cls, alloc] };
            let req: *mut AnyObject = unsafe { msg_send![raw_req, init] };
            if req.is_null() {
                return Err("failed to allocate VNRecognizeTextRequest".into());
            }

            // 0 = VNRequestTextRecognitionLevelAccurate
            unsafe {
                let _: () = msg_send![req, setRecognitionLevel: 0isize];
                let _: () = msg_send![req, setUsesLanguageCorrection: Bool::YES];
            }

            let active_lang = if let Some(lang_tag) = language.filter(|s| !s.trim().is_empty()) {
                let ns_lang = ns_string(lang_tag);
                if !ns_lang.is_null() {
                    let lang_arr: *mut AnyObject =
                        unsafe { msg_send![arr_cls, arrayWithObject: ns_lang] };
                    if !lang_arr.is_null() {
                        unsafe {
                            let _: () = msg_send![req, setRecognitionLanguages: lang_arr];
                        }
                    }
                }
                lang_tag.to_owned()
            } else {
                let sel = Sel::register(c"setAutomaticallyDetectsLanguage:");
                let responds: Bool = unsafe { msg_send![req, respondsToSelector: sel] };
                if responds.as_bool() {
                    unsafe {
                        let _: () = msg_send![req, setAutomaticallyDetectsLanguage: Bool::YES];
                    }
                }
                "auto".to_owned()
            };

            let reqs: *mut AnyObject = unsafe { msg_send![arr_cls, arrayWithObject: req] };
            let raw_handler: *mut AnyObject = unsafe { msg_send![handler_cls, alloc] };
            let handler: *mut AnyObject =
                unsafe { msg_send![raw_handler, initWithURL: url, options: empty_dict] };
            if handler.is_null() {
                unsafe {
                    let _: () = msg_send![req, release];
                }
                return Err("failed to initialize VNImageRequestHandler".into());
            }

            let mut err: *mut AnyObject = ptr::null_mut();
            let ok: Bool = unsafe { msg_send![handler, performRequests: reqs, error: &mut err] };
            if !ok.as_bool() {
                let msg = if !err.is_null() {
                    let desc: *mut AnyObject = unsafe { msg_send![err, localizedDescription] };
                    ns_to_string(desc).unwrap_or_else(|| "Vision OCR failed".into())
                } else {
                    "Vision OCR failed".into()
                };
                unsafe {
                    let _: () = msg_send![handler, release];
                    let _: () = msg_send![req, release];
                }
                return Err(msg);
            }

            let results: *mut AnyObject = unsafe { msg_send![req, results] };
            let mut lines = Vec::new();
            if !results.is_null() {
                let count: usize = unsafe { msg_send![results, count] };
                for i in 0..count {
                    let obs: *mut AnyObject = unsafe { msg_send![results, objectAtIndex: i] };
                    if obs.is_null() {
                        continue;
                    }
                    let cands: *mut AnyObject = unsafe { msg_send![obs, topCandidates: 1usize] };
                    if cands.is_null() {
                        continue;
                    }
                    let first: *mut AnyObject = unsafe { msg_send![cands, firstObject] };
                    if first.is_null() {
                        continue;
                    }
                    let ns_txt: *mut AnyObject = unsafe { msg_send![first, string] };
                    if let Some(s) = ns_to_string(ns_txt)
                        && !s.is_empty()
                    {
                        lines.push(OcrLine { text: s });
                    }
                }
            }

            unsafe {
                let _: () = msg_send![handler, release];
                let _: () = msg_send![req, release];
            }

            let text = lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            Ok(OcrResult {
                text,
                lines,
                language: active_lang,
            })
        })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use std::path::Path;

    use mioclip_exec::{ClipboardImageInfo, OcrResult};

    pub(super) fn capture_screen_region(
        _dest_dir: &Path,
    ) -> Result<Option<ClipboardImageInfo>, String> {
        Err("Region screen capture is currently supported on Windows and macOS".into())
    }

    pub(super) fn recognize_ocr(
        _image_path: &Path,
        _language: Option<&str>,
    ) -> Result<OcrResult, String> {
        let _ = super::MAX_OCR_IMAGE_BYTES;
        Err("System offline OCR is currently supported on Windows and macOS".into())
    }
}

pub(crate) fn capture_screen_region(dest_dir: &Path) -> Result<Option<ClipboardImageInfo>, String> {
    let _guard = acquire_capture_guard()?;
    platform::capture_screen_region(dest_dir)
}

pub(crate) fn recognize_ocr(
    image_path: &Path,
    language: Option<&str>,
) -> Result<OcrResult, String> {
    platform::recognize_ocr(image_path, language)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_cjk_ocr_spaces_strips_cjk_gaps_and_keeps_latin_spaces() {
        assert_eq!(clean_cjk_ocr_spaces("今 天 下 午"), "今天下午");
        assert_eq!(
            clean_cjk_ocr_spaces("使 用 MioClip v0.7.0 进 行 识 别"),
            "使用 MioClip v0.7.0 进行识别"
        );
        assert_eq!(clean_cjk_ocr_spaces("第 一 行\n第 二 行"), "第一行\n第二行");
        assert_eq!(clean_cjk_ocr_spaces("Hello World"), "Hello World");
        assert_eq!(clean_cjk_ocr_spaces("你 好 ， 世 界 ！"), "你好，世界！");
    }

    #[test]
    fn preprocess_dark_small_image_inverts_and_upscales() {
        use image::{ImageEncoder as _, Rgb, RgbImage};
        let mut img = RgbImage::from_pixel(40, 20, Rgb([16, 16, 16]));
        img.put_pixel(10, 10, Rgb([240, 240, 240]));
        let mut raw = Vec::new();
        image::codecs::png::PngEncoder::new(&mut raw)
            .write_image(img.as_raw(), 40, 20, image::ExtendedColorType::Rgb8)
            .unwrap();

        let processed = preprocess_image_for_winrt_ocr(&raw).unwrap();
        let out = image::load_from_memory(&processed).unwrap().to_rgb8();
        assert_eq!(out.dimensions(), (80, 40));
        // Dark background [16,16,16] should be inverted to bright light background.
        let bg = out.get_pixel(0, 0);
        assert!(bg[0] > 200 && bg[1] > 200 && bg[2] > 200);
    }
}
