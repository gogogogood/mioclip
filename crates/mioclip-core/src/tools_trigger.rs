//! Game-safe extra mouse trigger monitor for the Tools Bar (middle-button hold).
//!
//! - Windows: uses Raw Input (`WM_INPUT` + `RIDEV_INPUTSINK`) on a hidden `HWND_MESSAGE`
//!   thread so it never blocks high-polling-rate gaming mice or modifies input streams,
//!   guarded by 4-layer gaming/fullscreen suppression (hidden cursor, clipped cursor,
//!   `SHQueryUserNotificationState`, and borderless fullscreen detection).
//! - macOS: passive `CGEventTap` (`ListenOnly`) watching middle-button (`button == 2`)
//!   hold events with `AXFullScreen` suppression.

pub const MIDDLE_HOLD_MS: u32 = 300;
pub const MIDDLE_HOLD_MAX_DRIFT_PX: i32 = 10;

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct MiddleHoldTracker {
    active: bool,
    start_x: i32,
    start_y: i32,
}

impl MiddleHoldTracker {
    #[allow(dead_code)]
    pub(crate) fn is_active(&self) -> bool {
        self.active
    }

    #[allow(dead_code)]
    pub(crate) fn on_down(&mut self, x: i32, y: i32) {
        self.active = true;
        self.start_x = x;
        self.start_y = y;
    }

    /// Returns `true` when pointer drift exceeded [`MIDDLE_HOLD_MAX_DRIFT_PX`] and hold was cancelled.
    #[allow(dead_code)]
    pub(crate) fn on_move(&mut self, x: i32, y: i32) -> bool {
        if !self.active {
            return false;
        }
        let dx = x.saturating_sub(self.start_x).abs();
        let dy = y.saturating_sub(self.start_y).abs();
        if dx > MIDDLE_HOLD_MAX_DRIFT_PX || dy > MIDDLE_HOLD_MAX_DRIFT_PX {
            self.active = false;
            true
        } else {
            false
        }
    }

    #[allow(dead_code)]
    pub(crate) fn on_cancel(&mut self) {
        self.active = false;
    }

    /// Returns `true` if hold remained active and within drift tolerance, then resets state.
    #[allow(dead_code)]
    pub(crate) fn on_timer(&mut self, cur_x: i32, cur_y: i32) -> bool {
        if !self.active {
            return false;
        }
        self.active = false;
        let dx = cur_x.saturating_sub(self.start_x).abs();
        let dy = cur_y.saturating_sub(self.start_y).abs();
        dx <= MIDDLE_HOLD_MAX_DRIFT_PX && dy <= MIDDLE_HOLD_MAX_DRIFT_PX
    }
}

#[cfg(windows)]
mod platform {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::{OnceLock, mpsc};
    use std::thread::JoinHandle;

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::{
        GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
        RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEMOUSE, RegisterRawInputDevices,
    };
    use windows::Win32::UI::Shell::{
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSORINFO, CreateWindowExW, DefWindowProcW, DestroyWindow,
        DispatchMessageW, GWL_STYLE, GWLP_USERDATA, GetClassNameW, GetClipCursor, GetCursorInfo,
        GetCursorPos, GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowLongPtrW,
        GetWindowLongW, GetWindowRect, HWND_MESSAGE, KillTimer, MSG, PostMessageW,
        RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_HWHEEL, RI_MOUSE_LEFT_BUTTON_DOWN,
        RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP, RI_MOUSE_RIGHT_BUTTON_DOWN,
        RI_MOUSE_WHEEL, RegisterClassW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SetTimer, SetWindowLongPtrW, TranslateMessage, WINDOW_EX_STYLE,
        WINDOW_STYLE, WM_CLOSE, WM_DESTROY, WM_INPUT, WM_TIMER, WNDCLASSW, WS_CAPTION,
    };
    use windows::core::w;

    use super::{MIDDLE_HOLD_MS, MiddleHoldTracker};

    const HOLD_TIMER_ID: usize = 0x4D49_4F54;
    const CLIP_MARGIN_PX: i32 = 16;

    struct CallbackBox(Box<dyn Fn() + Send + 'static>);

    thread_local! {
        static TRACKER: RefCell<MiddleHoldTracker> = RefCell::new(MiddleHoldTracker::default());
    }

    /// 4-layer gaming and fullscreen suppression check:
    /// 1. Hidden cursor (`GetCursorInfo`)
    /// 2. Cursor confined inside a sub-rect of the virtual screen (`GetClipCursor`)
    /// 3. Direct3D fullscreen or presentation mode (`SHQueryUserNotificationState`)
    /// 4. Borderless fullscreen foreground window covering its monitor
    pub fn is_gaming_or_fullscreen() -> bool {
        // Layer 1: hidden cursor (FPS / 3D games)
        let mut ci = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetCursorInfo(&mut ci) }.is_ok() && (ci.flags.0 & CURSOR_SHOWING.0) == 0 {
            return true;
        }

        // Layer 2: clipped cursor (MOBA / RTS / windowed-locked games)
        let mut clip = RECT::default();
        if unsafe { GetClipCursor(&mut clip) }.is_ok() {
            let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
            let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
            let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
            let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
            if vw > 0 && vh > 0 && clip.right > clip.left && clip.bottom > clip.top {
                let inset_left = clip.left - vx;
                let inset_top = clip.top - vy;
                let inset_right = (vx + vw) - clip.right;
                let inset_bottom = (vy + vh) - clip.bottom;
                if inset_left > CLIP_MARGIN_PX
                    || inset_top > CLIP_MARGIN_PX
                    || inset_right > CLIP_MARGIN_PX
                    || inset_bottom > CLIP_MARGIN_PX
                {
                    return true;
                }
            }
        }

        // Layer 3: system notification state (exclusive D3D fullscreen / presentation)
        let notif_state = unsafe { SHQueryUserNotificationState() }.ok();
        if matches!(
            notif_state,
            Some(QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
        ) {
            return true;
        }

        // Layer 4: borderless fullscreen foreground window covering its monitor
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_invalid() && !crate::win::is_current_process_window(fg) {
            let mut cls_buf = [0u16; 64];
            let cls_len = unsafe { GetClassNameW(fg, &mut cls_buf) };
            if cls_len > 0 {
                let cls = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
                if matches!(
                    cls.as_str(),
                    "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
                ) {
                    return false;
                }
            }
            let mut win_rect = RECT::default();
            if unsafe { GetWindowRect(fg, &mut win_rect) }.is_ok() {
                let hmon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
                let mut mi = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
                    let m = mi.rcMonitor;
                    let covers_monitor = win_rect.left <= m.left
                        && win_rect.top <= m.top
                        && win_rect.right >= m.right
                        && win_rect.bottom >= m.bottom;
                    if covers_monitor {
                        let style = unsafe { GetWindowLongW(fg, GWL_STYLE) } as u32;
                        let borderless = (style & WS_CAPTION.0) == 0;
                        if borderless || notif_state == Some(QUNS_BUSY) {
                            return true;
                        }
                    }
                }
            }
        }

        false
    }

    fn cancel_hold(hwnd: HWND) {
        TRACKER.with(|t| t.borrow_mut().on_cancel());
        unsafe {
            let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_INPUT => {
                let mut size = size_of::<RAWINPUT>() as u32;
                let mut raw_buf = std::mem::MaybeUninit::<RAWINPUT>::zeroed();
                let got = unsafe {
                    GetRawInputData(
                        HRAWINPUT(lparam.0 as *mut c_void),
                        RID_INPUT,
                        Some(raw_buf.as_mut_ptr().cast()),
                        &mut size,
                        size_of::<RAWINPUTHEADER>() as u32,
                    )
                };
                if got != u32::MAX && got as usize >= size_of::<RAWINPUTHEADER>() {
                    let raw = unsafe { raw_buf.assume_init_ref() };
                    if raw.header.dwType == RIM_TYPEMOUSE.0 {
                        let mouse = unsafe { &raw.data.mouse };
                        let flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags } as u32;
                        let middle_down = (flags & RI_MOUSE_MIDDLE_BUTTON_DOWN) != 0;
                        let cancel_flags = RI_MOUSE_MIDDLE_BUTTON_UP
                            | RI_MOUSE_LEFT_BUTTON_DOWN
                            | RI_MOUSE_RIGHT_BUTTON_DOWN
                            | RI_MOUSE_BUTTON_4_DOWN
                            | RI_MOUSE_BUTTON_5_DOWN
                            | RI_MOUSE_WHEEL
                            | RI_MOUSE_HWHEEL;
                        let has_cancel = (flags & cancel_flags) != 0;
                        let active = TRACKER.with(|t| t.borrow().is_active());

                        if !active && !middle_down {
                            return LRESULT(0);
                        }
                        if has_cancel {
                            cancel_hold(hwnd);
                            return LRESULT(0);
                        }
                        if middle_down {
                            if !is_gaming_or_fullscreen() {
                                let mut pt = POINT::default();
                                let _ = unsafe { GetCursorPos(&mut pt) };
                                TRACKER.with(|t| t.borrow_mut().on_down(pt.x, pt.y));
                                unsafe {
                                    let _ =
                                        SetTimer(Some(hwnd), HOLD_TIMER_ID, MIDDLE_HOLD_MS, None);
                                }
                            }
                            return LRESULT(0);
                        }
                        if active && (mouse.lLastX != 0 || mouse.lLastY != 0) {
                            let mut pt = POINT::default();
                            let _ = unsafe { GetCursorPos(&mut pt) };
                            let cancelled = TRACKER.with(|t| t.borrow_mut().on_move(pt.x, pt.y));
                            if cancelled {
                                unsafe {
                                    let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
                                }
                            }
                        }
                    }
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == HOLD_TIMER_ID {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), HOLD_TIMER_ID);
                    }
                    let mut pt = POINT::default();
                    let _ = unsafe { GetCursorPos(&mut pt) };
                    let fire = TRACKER.with(|t| t.borrow_mut().on_timer(pt.x, pt.y));
                    if fire && !is_gaming_or_fullscreen() {
                        let raw_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
                        if raw_ptr != 0 {
                            let cb = unsafe { &*(raw_ptr as *const CallbackBox) };
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                (cb.0)();
                            }));
                        }
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                cancel_hold(hwnd);
                let rid = RAWINPUTDEVICE {
                    usUsagePage: 0x01,
                    usUsage: 0x02,
                    dwFlags: RIDEV_REMOVE,
                    hwndTarget: HWND::default(),
                };
                unsafe {
                    let _ = RegisterRawInputDevices(&[rid], size_of::<RAWINPUTDEVICE>() as u32);
                    let _ = DestroyWindow(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub struct ToolsTriggerMonitor {
        hwnd: usize,
        handle: Option<JoinHandle<()>>,
    }

    impl ToolsTriggerMonitor {
        pub fn start<F: Fn() + Send + 'static>(on_trigger: F) -> anyhow::Result<Self> {
            let (ready_tx, ready_rx) = mpsc::channel::<anyhow::Result<usize>>();
            let cb_box = Box::new(CallbackBox(Box::new(on_trigger)));
            let handle = std::thread::Builder::new()
                .name("mioclip-tools-trig".into())
                .spawn(move || {
                    static CLASS_INIT: OnceLock<Result<(), String>> = OnceLock::new();
                    let hinstance = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
                    let class_name = w!("MioClipToolsTrigger");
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
                            w!("MioClipToolsTrigger"),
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
                    let rid = RAWINPUTDEVICE {
                        usUsagePage: 0x01,
                        usUsage: 0x02,
                        dwFlags: RIDEV_INPUTSINK,
                        hwndTarget: hwnd,
                    };
                    if let Err(e) = unsafe {
                        RegisterRawInputDevices(&[rid], size_of::<RAWINPUTDEVICE>() as u32)
                    } {
                        unsafe {
                            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                            drop(Box::from_raw(raw_cb));
                            let _ = DestroyWindow(hwnd);
                        }
                        let _ = ready_tx
                            .send(Err(anyhow::anyhow!("RegisterRawInputDevices failed: {e}")));
                        return;
                    }

                    if ready_tx.send(Ok(hwnd.0 as usize)).is_err() {
                        let rem = RAWINPUTDEVICE {
                            usUsagePage: 0x01,
                            usUsage: 0x02,
                            dwFlags: RIDEV_REMOVE,
                            hwndTarget: HWND::default(),
                        };
                        unsafe {
                            let _ =
                                RegisterRawInputDevices(&[rem], size_of::<RAWINPUTDEVICE>() as u32);
                            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                            drop(Box::from_raw(raw_cb));
                            let _ = DestroyWindow(hwnd);
                        }
                        return;
                    }

                    let mut msg = MSG::default();
                    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                        let _ = unsafe { TranslateMessage(&msg) };
                        unsafe { DispatchMessageW(&msg) };
                    }
                    TRACKER.with(|t| t.borrow_mut().on_cancel());
                    unsafe {
                        drop(Box::from_raw(raw_cb));
                    }
                })?;

            match ready_rx.recv() {
                Ok(Ok(hwnd)) => Ok(Self {
                    hwnd,
                    handle: Some(handle),
                }),
                Ok(Err(e)) => {
                    let _ = handle.join();
                    Err(e)
                }
                Err(_) => {
                    let _ = handle.join();
                    Err(anyhow::anyhow!(
                        "tools trigger monitor thread exited before startup"
                    ))
                }
            }
        }
    }

    impl Drop for ToolsTriggerMonitor {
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

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use crate::macos::ffi::{
        AXUIElementCreateApplication, CFMachPortCreateRunLoopSource, CFMachPortRef, CFRelease,
        CFRetain, CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRef, CFRunLoopRun,
        CFRunLoopStop, CFRunLoopWakeUp, CFTypeRef, CGEventGetIntegerValueField, CGEventGetLocation,
        CGEventMask, CGEventRef, CGEventTapCreate, CGEventTapEnable, CGEventTapProxy, CGEventType,
        CfGuard, K_CG_EVENT_KEY_DOWN, K_CG_EVENT_LEFT_MOUSE_DOWN, K_CG_EVENT_OTHER_MOUSE_DOWN,
        K_CG_EVENT_OTHER_MOUSE_DRAGGED, K_CG_EVENT_OTHER_MOUSE_UP, K_CG_EVENT_RIGHT_MOUSE_DOWN,
        K_CG_EVENT_SCROLL_WHEEL, K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT,
        K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT, K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
        K_CG_HEAD_INSERT_EVENT_TAP, K_CG_MOUSE_EVENT_BUTTON_NUMBER, K_CG_SESSION_EVENT_TAP,
        ax_copy_attr, ax_copy_bool, kCFRunLoopCommonModes,
    };

    use super::{MIDDLE_HOLD_MS, MiddleHoldTracker};

    static TAP_PTR: AtomicUsize = AtomicUsize::new(0);
    static HOLD_GEN: AtomicU64 = AtomicU64::new(0);
    static TRACKER: Mutex<MiddleHoldTracker> = Mutex::new(MiddleHoldTracker {
        active: false,
        start_x: 0,
        start_y: 0,
    });
    type TriggerCb = Arc<Mutex<Box<dyn Fn() + Send + 'static>>>;
    type StopFlag = Arc<(Mutex<bool>, Condvar)>;
    static CALLBACK: Mutex<Option<TriggerCb>> = Mutex::new(None);
    static STOP_FLAG: Mutex<Option<StopFlag>> = Mutex::new(None);

    pub fn is_gaming_or_fullscreen() -> bool {
        let Some(fg) = crate::win::foreground_window() else {
            return false;
        };
        if crate::win::is_current_process_window(fg) {
            return false;
        }
        #[allow(clippy::unnecessary_cast)]
        let pid = fg.0 as i32;
        if pid <= 0 {
            return false;
        }
        let app = unsafe { AXUIElementCreateApplication(pid) };
        let Some(app_guard) = CfGuard::new(app as CFTypeRef) else {
            return false;
        };
        let Some(win_guard) = ax_copy_attr(app_guard.as_ptr().cast_mut(), "AXFocusedWindow") else {
            return false;
        };
        ax_copy_bool(win_guard.as_ptr().cast_mut(), "AXFullScreen").unwrap_or(false)
    }

    fn cancel_hold() {
        HOLD_GEN.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut t) = TRACKER.lock() {
            t.on_cancel();
        }
    }

    unsafe extern "C" fn tap_callback(
        _proxy: CGEventTapProxy,
        event_type: CGEventType,
        event: CGEventRef,
        _user_info: *mut c_void,
    ) -> CGEventRef {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if event_type == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT
                || event_type == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
            {
                let tap = TAP_PTR.load(Ordering::Acquire) as CFMachPortRef;
                if !tap.is_null() {
                    unsafe {
                        CGEventTapEnable(tap, true);
                    }
                }
                return;
            }
            if event.is_null() {
                return;
            }
            match event_type {
                K_CG_EVENT_OTHER_MOUSE_DOWN => {
                    let btn = unsafe {
                        CGEventGetIntegerValueField(event, K_CG_MOUSE_EVENT_BUTTON_NUMBER)
                    };
                    if btn == 2 && !is_gaming_or_fullscreen() {
                        let pt = unsafe { CGEventGetLocation(event) };
                        let x = pt.x.round() as i32;
                        let y = pt.y.round() as i32;
                        let hold_gen = HOLD_GEN.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                        if let Ok(mut t) = TRACKER.lock() {
                            t.on_down(x, y);
                        }
                        let stop = STOP_FLAG.lock().ok().and_then(|g| g.clone());
                        let cb = CALLBACK.lock().ok().and_then(|g| g.clone());
                        let _ = std::thread::Builder::new()
                            .name("mioclip-tools-hold".into())
                            .spawn(move || {
                                if let Some(pair) = stop {
                                    let (lock, cv) = &*pair;
                                    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                                    if *guard {
                                        return;
                                    }
                                    let (after, _) = cv
                                        .wait_timeout(
                                            guard,
                                            Duration::from_millis(MIDDLE_HOLD_MS as u64),
                                        )
                                        .unwrap_or_else(|e| e.into_inner());
                                    if *after {
                                        return;
                                    }
                                } else {
                                    std::thread::sleep(Duration::from_millis(
                                        MIDDLE_HOLD_MS as u64,
                                    ));
                                }
                                if HOLD_GEN.load(Ordering::Acquire) != hold_gen {
                                    return;
                                }
                                let cur = crate::win::cursor_pos();
                                let fire = TRACKER
                                    .lock()
                                    .ok()
                                    .is_some_and(|mut t| t.on_timer(cur.x, cur.y));
                                if fire
                                    && !is_gaming_or_fullscreen()
                                    && let Some(f) = cb
                                    && let Ok(guard) = f.lock()
                                {
                                    (*guard)();
                                }
                            });
                    } else {
                        cancel_hold();
                    }
                }
                K_CG_EVENT_OTHER_MOUSE_UP
                | K_CG_EVENT_LEFT_MOUSE_DOWN
                | K_CG_EVENT_RIGHT_MOUSE_DOWN
                | K_CG_EVENT_SCROLL_WHEEL
                | K_CG_EVENT_KEY_DOWN => {
                    cancel_hold();
                }
                K_CG_EVENT_OTHER_MOUSE_DRAGGED => {
                    let pt = unsafe { CGEventGetLocation(event) };
                    let cancelled = TRACKER
                        .lock()
                        .ok()
                        .is_some_and(|mut t| t.on_move(pt.x.round() as i32, pt.y.round() as i32));
                    if cancelled {
                        HOLD_GEN.fetch_add(1, Ordering::AcqRel);
                    }
                }
                _ => {}
            }
        }));
        event
    }

    pub struct ToolsTriggerMonitor {
        run_loop: Mutex<usize>,
        stop: Arc<(Mutex<bool>, Condvar)>,
        handle: Option<JoinHandle<()>>,
    }

    impl ToolsTriggerMonitor {
        pub fn start<F: Fn() + Send + 'static>(on_trigger: F) -> anyhow::Result<Self> {
            let stop = Arc::new((Mutex::new(false), Condvar::new()));
            let stop_bg = Arc::clone(&stop);
            let cb_wrap: TriggerCb = Arc::new(Mutex::new(Box::new(on_trigger)));
            let (ready_tx, ready_rx) = std::sync::mpsc::channel::<anyhow::Result<usize>>();
            let handle = std::thread::Builder::new()
                .name("mioclip-tools-trig".into())
                .spawn(move || {
                    let mask: CGEventMask = (1u64 << K_CG_EVENT_OTHER_MOUSE_DOWN)
                        | (1u64 << K_CG_EVENT_OTHER_MOUSE_UP)
                        | (1u64 << K_CG_EVENT_OTHER_MOUSE_DRAGGED)
                        | (1u64 << K_CG_EVENT_LEFT_MOUSE_DOWN)
                        | (1u64 << K_CG_EVENT_RIGHT_MOUSE_DOWN)
                        | (1u64 << K_CG_EVENT_SCROLL_WHEEL)
                        | (1u64 << K_CG_EVENT_KEY_DOWN);
                    let tap = unsafe {
                        CGEventTapCreate(
                            K_CG_SESSION_EVENT_TAP,
                            K_CG_HEAD_INSERT_EVENT_TAP,
                            K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                            mask,
                            Some(tap_callback),
                            ptr::null_mut(),
                        )
                    };
                    let Some(_tap_guard) = CfGuard::new(tap) else {
                        let _ = ready_tx.send(Err(anyhow::anyhow!(
                            "CGEventTapCreate returned null (Accessibility permission required)"
                        )));
                        return;
                    };
                    let source = unsafe { CFMachPortCreateRunLoopSource(ptr::null(), tap, 0) };
                    let Some(_source_guard) = CfGuard::new(source) else {
                        let _ = ready_tx.send(Err(anyhow::anyhow!(
                            "CFMachPortCreateRunLoopSource returned null"
                        )));
                        return;
                    };
                    if let Ok(mut g) = CALLBACK.lock() {
                        *g = Some(cb_wrap);
                    }
                    if let Ok(mut g) = STOP_FLAG.lock() {
                        *g = Some(stop_bg);
                    }
                    TAP_PTR.store(tap as usize, Ordering::Release);
                    let rl = unsafe { CFRunLoopGetCurrent() };
                    unsafe {
                        if !rl.is_null() {
                            CFRetain(rl as CFTypeRef);
                        }
                        CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
                        CGEventTapEnable(tap, true);
                    }
                    if ready_tx.send(Ok(rl as usize)).is_err() {
                        TAP_PTR.store(0, Ordering::Release);
                        if !rl.is_null() {
                            unsafe {
                                CFRelease(rl as CFTypeRef);
                            }
                        }
                        return;
                    }
                    unsafe {
                        CFRunLoopRun();
                    }
                    TAP_PTR.store(0, Ordering::Release);
                    cancel_hold();
                    if let Ok(mut g) = CALLBACK.lock() {
                        *g = None;
                    }
                    if let Ok(mut g) = STOP_FLAG.lock() {
                        *g = None;
                    }
                })?;

            match ready_rx.recv() {
                Ok(Ok(addr)) => Ok(Self {
                    run_loop: Mutex::new(addr),
                    stop,
                    handle: Some(handle),
                }),
                Ok(Err(e)) => {
                    let _ = handle.join();
                    Err(e)
                }
                Err(_) => {
                    let _ = handle.join();
                    Err(anyhow::anyhow!(
                        "tools trigger monitor thread died during startup"
                    ))
                }
            }
        }
    }

    impl Drop for ToolsTriggerMonitor {
        fn drop(&mut self) {
            cancel_hold();
            let (lock, cv) = &*self.stop;
            if let Ok(mut stopped) = lock.lock() {
                *stopped = true;
                cv.notify_all();
            }
            let addr = self
                .run_loop
                .lock()
                .map(|mut g| std::mem::replace(&mut *g, 0))
                .unwrap_or(0);
            if addr != 0 {
                let rl = addr as CFRunLoopRef;
                unsafe {
                    CFRunLoopStop(rl);
                    CFRunLoopWakeUp(rl);
                }
            }
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
            if addr != 0 {
                unsafe {
                    CFRelease(addr as CFTypeRef);
                }
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    pub fn is_gaming_or_fullscreen() -> bool {
        false
    }

    pub struct ToolsTriggerMonitor;

    impl ToolsTriggerMonitor {
        pub fn start<F: Fn() + Send + 'static>(_on_trigger: F) -> anyhow::Result<Self> {
            Ok(Self)
        }
    }
}

pub use platform::{ToolsTriggerMonitor, is_gaming_or_fullscreen};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_hold_tracker_enforces_drift_and_cancel() {
        let mut t = MiddleHoldTracker::default();
        assert!(!t.on_timer(0, 0));

        // Still within 10px -> triggers once and resets.
        t.on_down(100, 200);
        assert!(!t.on_move(107, 208));
        assert!(t.is_active());
        assert!(t.on_timer(110, 190));
        assert!(!t.is_active());
        assert!(!t.on_timer(110, 190));

        // Drifts > 10px -> cancelled immediately.
        t.on_down(100, 200);
        assert!(t.on_move(111, 200));
        assert!(!t.is_active());
        assert!(!t.on_timer(100, 200));

        // Explicit cancel -> timer does not fire.
        t.on_down(50, 50);
        t.on_cancel();
        assert!(!t.on_timer(50, 50));
    }

    #[cfg(windows)]
    #[test]
    fn windows_monitor_starts_restarts_and_drops_cleanly() {
        let m1 = ToolsTriggerMonitor::start(|| {}).expect("start 1");
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(m1);

        let m2 = ToolsTriggerMonitor::start(|| {}).expect("start 2");
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(m2);
    }

    #[cfg(windows)]
    #[test]
    fn windows_gaming_guard_runs_without_panic_and_reports_state() {
        use std::mem::size_of;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
        };
        use windows::Win32::UI::Shell::SHQueryUserNotificationState;
        use windows::Win32::UI::WindowsAndMessaging::{
            CURSOR_SHOWING, CURSORINFO, GWL_STYLE, GetClassNameW, GetClipCursor, GetCursorInfo,
            GetForegroundWindow, GetSystemMetrics, GetWindowLongW, GetWindowRect,
            SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
            WS_CAPTION,
        };

        let suppressed = is_gaming_or_fullscreen();

        let mut ci = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let cursor_ok = unsafe { GetCursorInfo(&mut ci) }.is_ok();
        let cursor_showing = (ci.flags.0 & CURSOR_SHOWING.0) != 0;

        let mut clip = RECT::default();
        let clip_ok = unsafe { GetClipCursor(&mut clip) }.is_ok();
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };

        let notif_state = unsafe { SHQueryUserNotificationState() }.ok();

        let fg = unsafe { GetForegroundWindow() };
        let mut cls = String::new();
        let mut win_rect = RECT::default();
        let mut mon_rect = RECT::default();
        let mut has_caption = false;
        let mut own_window = false;
        if !fg.is_invalid() {
            own_window = crate::win::is_current_process_window(fg);
            let mut buf = [0u16; 64];
            let len = unsafe { GetClassNameW(fg, &mut buf) };
            if len > 0 {
                cls = String::from_utf16_lossy(&buf[..len as usize]);
            }
            let _ = unsafe { GetWindowRect(fg, &mut win_rect) };
            let hmon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
                mon_rect = mi.rcMonitor;
            }
            let style = unsafe { GetWindowLongW(fg, GWL_STYLE) } as u32;
            has_caption = (style & WS_CAPTION.0) != 0;
        }

        eprintln!(
            "is_gaming_or_fullscreen={suppressed} | cursor_ok={cursor_ok} showing={cursor_showing} | \
             clip_ok={clip_ok} clip=({},{},{},{}) virt=({vx},{vy},{vw}x{vh}) | notif={notif_state:?} | \
             fg_valid={} own={own_window} cls={cls:?} has_caption={has_caption} \
             win=({},{},{},{}) mon=({},{},{},{})",
            clip.left,
            clip.top,
            clip.right,
            clip.bottom,
            !fg.is_invalid(),
            win_rect.left,
            win_rect.top,
            win_rect.right,
            win_rect.bottom,
            mon_rect.left,
            mon_rect.top,
            mon_rect.right,
            mon_rect.bottom,
        );
    }
}
