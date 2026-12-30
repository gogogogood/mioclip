//! Independent movable/pinned result bubble window management.

use super::*;

pub(super) const MAX_DETACHED_WINDOWS: usize = 8;

/// Invisible 8-direction resize grips straddling the visible card border inside
/// the transparent shadow padding (`8px` outside + `3px` inside; `14×14px` corners
/// stay clear of the top-right close button at `pt(6), pr(10)`).
fn frameless_resize_handles() -> Vec<View> {
    use nsh_core::desktop::ResizeEdge;
    let pad_l = crate::ui::action_bar::BAR_PAD_X;
    let pad_r = crate::ui::action_bar::BAR_PAD_X;
    let pad_t = crate::ui::action_bar::BAR_PAD_TOP;
    let pad_b = crate::ui::action_bar::BAR_PAD_BOTTOM;
    const OUT: f32 = 8.0;
    const IN: f32 = 3.0;
    const EDGE: f32 = OUT + IN;
    const CORNER: f32 = 14.0;
    vec![
        view()
            .test_id("detached-resize-top")
            .absolute()
            .top(px(pad_t - OUT))
            .left(px(pad_l - OUT + CORNER))
            .right(px(pad_r - OUT + CORNER))
            .h(px(EDGE))
            .window_resize(ResizeEdge::Top),
        view()
            .test_id("detached-resize-bottom")
            .absolute()
            .bottom(px(pad_b - OUT))
            .left(px(pad_l - OUT + CORNER))
            .right(px(pad_r - OUT + CORNER))
            .h(px(EDGE))
            .window_resize(ResizeEdge::Bottom),
        view()
            .test_id("detached-resize-left")
            .absolute()
            .left(px(pad_l - OUT))
            .top(px(pad_t - OUT + CORNER))
            .bottom(px(pad_b - OUT + CORNER))
            .w(px(EDGE))
            .window_resize(ResizeEdge::Left),
        view()
            .test_id("detached-resize-right")
            .absolute()
            .right(px(pad_r - OUT))
            .top(px(pad_t - OUT + CORNER))
            .bottom(px(pad_b - OUT + CORNER))
            .w(px(EDGE))
            .window_resize(ResizeEdge::Right),
        view()
            .test_id("detached-resize-top-left")
            .absolute()
            .top(px(pad_t - OUT))
            .left(px(pad_l - OUT))
            .w(px(CORNER))
            .h(px(CORNER))
            .window_resize(ResizeEdge::TopLeft),
        view()
            .test_id("detached-resize-top-right")
            .absolute()
            .top(px(pad_t - OUT))
            .right(px(pad_r - OUT))
            .w(px(CORNER))
            .h(px(CORNER))
            .window_resize(ResizeEdge::TopRight),
        view()
            .test_id("detached-resize-bottom-left")
            .absolute()
            .bottom(px(pad_b - OUT))
            .left(px(pad_l - OUT))
            .w(px(CORNER))
            .h(px(CORNER))
            .window_resize(ResizeEdge::BottomLeft),
        view()
            .test_id("detached-resize-bottom-right")
            .absolute()
            .bottom(px(pad_b - OUT))
            .right(px(pad_r - OUT))
            .w(px(CORNER))
            .h(px(CORNER))
            .window_resize(ResizeEdge::BottomRight),
    ]
}

pub(super) struct DetachedBubbleEntry {
    pub pin_id: u64,
    pub bubble_id: u64,
    pub extension_id: Option<String>,
    pub command_id: Option<String>,
    pub win: WindowRef,
    pub state_sig: Signal<ResultBubbleState>,
    pub ui_session: Option<crate::ui::ui_engine::UiSessionHandle>,
    pub always_on_top: Signal<bool>,
    pub auto_dismiss: bool,
}

fn screen_slot_suffix(wa: [f32; 4]) -> String {
    format!(
        "@s:{},{},{},{}",
        wa[0].round() as i32,
        wa[1].round() as i32,
        wa[2].round() as i32,
        wa[3].round() as i32
    )
}

fn work_area_for_logical_pt(pt: (f32, f32), fallback: Option<[f32; 4]>) -> Option<[f32; 4]> {
    #[cfg(windows)]
    {
        crate::backend::screens::ScreenLayout::current()
            .work_area_for_logical_point(pt)
            .or(fallback)
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        mioclip_core::win::monitor_work_area((pt.0.round() as i32, pt.1.round() as i32), 1.0)
            .or(fallback)
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = pt;
        fallback
    }
}

pub(super) struct DetachedBubbleCtx {
    pub backend: Rc<dyn AppBackend>,
    pub snapshot: Signal<AppSnapshot>,
    pub tab: Signal<usize>,
    pub open_ext_settings: Signal<Option<String>>,
    pub pinned_seq: Stored<u64>,
    pub pinned_windows: Stored<Vec<DetachedBubbleEntry>>,
    pub active_ui_bubble_id: Stored<u64>,
    pub owner: Owner,
    pub schedule_idle_trim: Rc<dyn Fn()>,
    pub show_main: Rc<dyn Fn()>,
    pub close_selection_bar_immediate: Rc<dyn Fn()>,
}

pub(super) fn build_open_detached_bubble(
    ctx: DetachedBubbleCtx,
) -> Rc<dyn Fn(ResultBubbleState, bool, bool)> {
    let DetachedBubbleCtx {
        backend,
        snapshot,
        tab,
        open_ext_settings,
        pinned_seq,
        pinned_windows,
        active_ui_bubble_id,
        owner,
        schedule_idle_trim,
        show_main,
        close_selection_bar_immediate,
    } = ctx;
    let open_detached_bubble: Rc<dyn Fn(ResultBubbleState, bool, bool)> = {
        let b_pin = backend.clone();
        let close_imm = close_selection_bar_immediate.clone();
        let show_pin_settings = Rc::clone(&show_main);
        let owner_pin = owner;
        Rc::new(
            move |res: ResultBubbleState, initial_on_top: bool, auto_dismiss: bool| {
                // If this streaming bubble_id already owns a detached window, update it in place.
                if res.bubble_id != 0 {
                    let existing = pinned_windows
                        .try_with(|wins| {
                            wins.iter().find(|e| e.bubble_id == res.bubble_id).map(|e| {
                                (
                                    e.state_sig,
                                    e.ui_session.clone(),
                                    e.always_on_top,
                                    e.win.clone(),
                                )
                            })
                        })
                        .flatten();
                    if let Some((st_sig, sess_opt, top_sig, wr)) = existing {
                        if let (Some(sess), Some(new_card)) = (sess_opt, res.ui_doc.clone()) {
                            sess.replace_top_doc(new_card);
                        }
                        let _ = st_sig.try_set(res);
                        if !top_sig.get_untracked() {
                            wr.focus();
                        }
                        return;
                    }
                }

                // Only keep one unpinned transient movable popup open at a time.
                if auto_dismiss {
                    let stale: Vec<WindowRef> = pinned_windows
                        .try_with(|wins| {
                            let mut out = Vec::new();
                            let mut i = 0;
                            while i < wins.len() {
                                if wins[i].auto_dismiss && !wins[i].always_on_top.get_untracked() {
                                    out.push(wins.remove(i).win);
                                } else {
                                    i += 1;
                                }
                            }
                            out
                        })
                        .unwrap_or_default();
                    for old_win in stale {
                        old_win.close();
                    }
                }

                // Enforce safety cap on detached windows by recycling the oldest one.
                let evicted: Vec<WindowRef> = pinned_windows
                    .try_with(|wins| {
                        let mut out = Vec::new();
                        while wins.len() >= MAX_DETACHED_WINDOWS {
                            out.push(wins.remove(0).win);
                        }
                        out
                    })
                    .unwrap_or_default();
                for old_win in evicted {
                    old_win.close();
                }

                let pin_id = pinned_seq
                    .try_with(|s| {
                        *s += 1;
                        *s
                    })
                    .unwrap_or(1);
                let bubble_id_for_entry = res.bubble_id;
                let entry_ext_id = b_pin.ui_extension_id(bubble_id_for_entry);
                let entry_cmd_id = b_pin.ui_command_id(bubble_id_for_entry);
                let (cur_bar_size, cur_ui_scale) = snapshot.with_untracked(|s| {
                    (
                        s.bar_size,
                        mioclip_runtime::settings::UiScale::factor_for_u8(s.ui_scale),
                    )
                });
                let is_resizable = res.window.is_resizable();
                let (mut wx, mut wy, mut tw, mut th) =
                    result_bubble_frame_scaled_for(&res, cur_bar_size, cur_ui_scale, true);
                let pos_mode =
                    b_pin.effective_window_position_mode(bubble_id_for_entry, &res.window);
                let base_slot_key = (bubble_id_for_entry != 0).then(|| {
                    res.window
                        .remember_position_key()
                        .map(str::to_owned)
                        .or_else(|| entry_cmd_id.clone())
                        .unwrap_or_else(|| "default".to_owned())
                });
                let size_slot_key = base_slot_key.as_deref().map(|k| format!("{k}::size"));
                let min_w = (res.window.min_width.unwrap_or(300) as f32 * cur_ui_scale).round()
                    + BAR_PAD_X * 2.0;
                let min_h = (res.window.min_height.unwrap_or(200) as f32 * cur_ui_scale).round()
                    + BAR_PAD_TOP
                    + BAR_PAD_BOTTOM;
                let apply_saved_size =
                    |w: &mut f32, h: &mut f32, saved: crate::backend::RememberedWindowBounds| {
                        if is_resizable {
                            if let Some(sw) = saved.w {
                                *w = sw.max(min_w).clamp(min_w, 1280.0);
                            }
                            if let Some(sh) = saved.h {
                                *h = sh.max(min_h).clamp(min_h, 1080.0);
                            }
                        }
                    };
                if let Some(base_key) = base_slot_key.as_deref() {
                    match pos_mode {
                        mioclip_ext::WindowPositionMode::Cursor => {
                            if is_resizable
                                && let Some(size_saved) = size_slot_key
                                    .as_deref()
                                    .and_then(|k| {
                                        b_pin.remembered_window_bounds(bubble_id_for_entry, k)
                                    })
                                    .or_else(|| {
                                        b_pin
                                            .remembered_window_bounds(bubble_id_for_entry, base_key)
                                    })
                            {
                                apply_saved_size(&mut tw, &mut th, size_saved);
                                (wx, wy) = clamp_bubble_origin(wx, wy, tw, th, res.work_area);
                            }
                        }
                        mioclip_ext::WindowPositionMode::Remember => {
                            if let Some(saved) =
                                b_pin.remembered_window_bounds(bubble_id_for_entry, base_key)
                            {
                                apply_saved_size(&mut tw, &mut th, saved);
                                let target_work_area =
                                    work_area_for_logical_pt((saved.x, saved.y), res.work_area);
                                (wx, wy) = clamp_bubble_origin(
                                    (saved.x - BAR_PAD_X).round(),
                                    (saved.y - BAR_PAD_TOP).round(),
                                    tw,
                                    th,
                                    target_work_area,
                                );
                            }
                        }
                        mioclip_ext::WindowPositionMode::PerScreen => {
                            let screen_saved = res.work_area.and_then(|wa| {
                                let sk = format!("{base_key}{}", screen_slot_suffix(wa));
                                b_pin.remembered_window_bounds(bubble_id_for_entry, &sk)
                            });
                            if let Some(saved) = screen_saved {
                                apply_saved_size(&mut tw, &mut th, saved);
                                (wx, wy) = clamp_bubble_origin(
                                    (saved.x - BAR_PAD_X).round(),
                                    (saved.y - BAR_PAD_TOP).round(),
                                    tw,
                                    th,
                                    res.work_area,
                                );
                            } else if is_resizable
                                && let Some(size_saved) = size_slot_key.as_deref().and_then(|k| {
                                    b_pin.remembered_window_bounds(bubble_id_for_entry, k)
                                })
                            {
                                apply_saved_size(&mut tw, &mut th, size_saved);
                                (wx, wy) = clamp_bubble_origin(wx, wy, tw, th, res.work_area);
                            }
                        }
                    }
                }
                let (cw, ch) = result_bubble_size_for(&res, true);

                // Detach ownership before closing the transient selection bar so
                // `close_selection_bar_immediate` does not cancel the stream being detached.
                if bubble_id_for_entry != 0 {
                    let _ = active_ui_bubble_id.try_with(|v| {
                        if *v == bubble_id_for_entry {
                            *v = 0;
                        }
                    });
                }
                close_imm();
                b_pin.dismiss_bar_keep_stream(bubble_id_for_entry);

                let mut pin_attrs = WindowAttributes::for_kind(WindowKind::Panel);
                pin_attrs.transparent = Some(true);
                pin_attrs.shadow = Some(false);
                pin_attrs.frame = Some(WindowFrameStyle::None);
                pin_attrs.backdrop = Some(Backdrop::None);
                // Open detached windows at Floating first so OS foreground-lock never spawns a
                // non-topmost window behind the active app; non-pinned detached windows drop back
                // to Normal right after initial presentation, while transient movable popups stay
                // floating and auto-close on blur / Esc.
                pin_attrs.title = Some("MioClip Result".to_owned());
                pin_attrs.level = Some(WindowLevel::Floating);
                pin_attrs.taskbar = Some(!initial_on_top && !auto_dismiss);
                // On macOS, activating an NSWindow activates the entire NSApplication,
                // pulling any open background Main Window above other apps. Keeping
                // `activate = false` gives `WindowKind::Panel` the `NonactivatingPanel`
                // style mask so `wr.focus()` still makes only this panel key (taking
                // keyboard input and firing `close_on_blur`) without raising sibling
                // windows or switching Spaces.
                #[cfg(target_os = "macos")]
                let activate_on_open = false;
                #[cfg(not(target_os = "macos"))]
                let activate_on_open = !initial_on_top;
                pin_attrs.activate = Some(activate_on_open);
                // On Windows/Linux, destroying the transient selection bar right before opening
                // an `auto_dismiss` panel can briefly bounce focus back to an open MioClip Main
                // Window and immediately trigger `close_on_blur`. Arm it after focus settles.
                #[cfg(target_os = "macos")]
                let initial_close_on_blur = auto_dismiss;
                #[cfg(not(target_os = "macos"))]
                let initial_close_on_blur = false;
                pin_attrs.close_on_blur = Some(initial_close_on_blur);
                // Card sessions handle Escape via the 7-level priority chain (Confirm -> ViewStack pop -> close).
                pin_attrs.close_on_escape = Some(auto_dismiss && res.ui_doc.is_none());
                pin_attrs.focusable = Some(true);
                pin_attrs.movable = Some(res.window.movable.unwrap_or(true));
                pin_attrs.resizable = Some(is_resizable);
                #[cfg(target_os = "macos")]
                {
                    pin_attrs.workspaces = Some(nsh_core::desktop::Workspaces::All);
                }
                if is_resizable {
                    let min_w = (res.window.min_width.unwrap_or(300) as f32 * cur_ui_scale).round()
                        + BAR_PAD_X * 2.0;
                    let min_h = (res.window.min_height.unwrap_or(200) as f32 * cur_ui_scale)
                        .round()
                        + BAR_PAD_TOP
                        + BAR_PAD_BOTTOM;
                    pin_attrs.min_size = Some(Some(size(px(min_w), px(min_h))));
                }

                let state_sig_entry = owner_pin.run(|| signal(res.clone()));
                let card_session_entry = res.ui_doc.clone().map(|card_init| {
                    owner_pin.run(|| {
                        crate::ui::ui_engine::UiSessionHandle::new(
                            mioclip_exec::ui::WindowId(bubble_id_for_entry),
                            card_init,
                        )
                    })
                });
                let card_session_for_content = card_session_entry.clone();
                let has_card_for_top = card_session_for_content.is_some();
                let always_on_top_sig = owner_pin.run(|| signal(initial_on_top));

                let b_copy = b_pin.clone();
                let b_paste = b_pin.clone();
                let b_close_stream = b_pin.clone();
                let b_save_pos = b_pin.clone();
                let base_slot_key_c = base_slot_key.clone();
                let size_slot_key_c = size_slot_key.clone();
                let initial_work_area = res.work_area;
                let show_pin_st = Rc::clone(&show_pin_settings);
                let trim_pin_close = schedule_idle_trim.clone();
                let opened = owner_pin.run(|| {
                    open_window(
                        app_window()
                            .id(format!("pinned-result-{pin_id}"))
                            .kind(WindowKind::Panel)
                            .title("MioClip Result")
                            .default_position(WindowPosition::At(point(px(wx), px(wy))))
                            .default_size(size(px(tw), px(th)))
                            .attributes(pin_attrs)
                            .on_open_change(move |ev| {
                                if !ev.open {
                                    if bubble_id_for_entry != 0 {
                                        b_close_stream.cancel_ui_stream(bubble_id_for_entry);
                                        b_close_stream
                                            .set_ui_pinned_alive(bubble_id_for_entry, false);
                                    }
                                    let became_empty = pinned_windows
                                        .try_with(|wins| {
                                            wins.retain(|e| e.pin_id != pin_id);
                                            wins.is_empty()
                                        })
                                        .unwrap_or(false);
                                    if became_empty {
                                        trim_pin_close();
                                    }
                                }
                            })
                            .content(move || {
                                if let Some(base_key) = base_slot_key_c.clone() {
                                    let b_sp_bounds = b_save_pos.clone();
                                    let size_key_c = size_slot_key_c.clone();
                                    current_window().on_bounds_change(move |bounds| {
                                        if is_resizable && let Some(sk) = size_key_c.as_deref() {
                                            b_sp_bounds.save_remembered_window_bounds(
                                                bubble_id_for_entry,
                                                sk,
                                                crate::backend::RememberedWindowBounds {
                                                    x: 0.0,
                                                    y: 0.0,
                                                    w: Some(bounds.size.width.0),
                                                    h: Some(bounds.size.height.0),
                                                },
                                            );
                                        }
                                        let saved_bounds = crate::backend::RememberedWindowBounds {
                                            x: bounds.origin.x.0 + BAR_PAD_X,
                                            y: bounds.origin.y.0 + BAR_PAD_TOP,
                                            w: is_resizable.then_some(bounds.size.width.0),
                                            h: is_resizable.then_some(bounds.size.height.0),
                                        };
                                        match pos_mode {
                                            mioclip_ext::WindowPositionMode::Cursor => {}
                                            mioclip_ext::WindowPositionMode::Remember => {
                                                b_sp_bounds.save_remembered_window_bounds(
                                                    bubble_id_for_entry,
                                                    &base_key,
                                                    saved_bounds,
                                                );
                                            }
                                            mioclip_ext::WindowPositionMode::PerScreen => {
                                                let center = (
                                                    bounds.origin.x.0 + bounds.size.width.0 * 0.5,
                                                    bounds.origin.y.0 + bounds.size.height.0 * 0.5,
                                                );
                                                if let Some(wa) = work_area_for_logical_pt(
                                                    center,
                                                    initial_work_area,
                                                ) {
                                                    let sk = format!(
                                                        "{base_key}{}",
                                                        screen_slot_suffix(wa)
                                                    );
                                                    b_sp_bounds.save_remembered_window_bounds(
                                                        bubble_id_for_entry,
                                                        &sk,
                                                        saved_bounds,
                                                    );
                                                }
                                            }
                                        }
                                    });
                                }
                                let feedback = signal(None::<SharedString>);
                                let fb_gen = stored(0_u64);
                                let flash = move |msg: SharedString| {
                                    let tok = fb_gen
                                        .try_with(|g| {
                                            *g += 1;
                                            *g
                                        })
                                        .unwrap_or(1);
                                    let _ = feedback.try_set(Some(msg));
                                    spawn(async move {
                                        timer(Duration::from_millis(1200)).await;
                                        if fb_gen.try_with(|g| *g == tok).unwrap_or(false) {
                                            let _ = feedback.try_set(None);
                                        }
                                    });
                                };
                                let close_self = move || {
                                    let wr = pinned_windows
                                        .try_with(|wins| {
                                            wins.iter()
                                                .find(|e| e.pin_id == pin_id)
                                                .map(|e| e.win.clone())
                                        })
                                        .flatten();
                                    if let Some(w) = wr {
                                        w.close();
                                    }
                                };
                                let toggle_top = move || {
                                    let next = !always_on_top_sig.get_untracked();
                                    let _ = always_on_top_sig.try_set(next);
                                    let wr = pinned_windows
                                        .try_with(|wins| {
                                            wins.iter()
                                                .find(|e| e.pin_id == pin_id)
                                                .map(|e| e.win.clone())
                                        })
                                        .flatten();
                                    if let Some(w) = wr {
                                        let mut attrs = WindowAttributes::default();
                                        if auto_dismiss {
                                            attrs.level = Some(WindowLevel::Floating);
                                            attrs.taskbar = Some(false);
                                            attrs.close_on_blur = Some(!next);
                                            attrs.close_on_escape =
                                                Some(!next && !has_card_for_top);
                                        } else {
                                            attrs.level = Some(if next {
                                                WindowLevel::Floating
                                            } else {
                                                WindowLevel::Normal
                                            });
                                            attrs.taskbar = Some(!next);
                                            attrs.close_on_blur = Some(false);
                                            attrs.close_on_escape = Some(false);
                                        }
                                        w.set(attrs);
                                    }
                                    flash(t_owned(if next { "已置顶" } else { "已取消置顶" }));
                                };

                                let b_cp = b_copy.clone();
                                let b_ps = b_paste.clone();
                                let b_ev = b_copy.clone();
                                let b_sp = b_copy.clone();
                                let b_au = b_copy.clone();
                                let b_ur = b_copy.clone();
                                let b_st = b_copy.clone();
                                let show_st = Rc::clone(&show_pin_st);
                                let bubble_id_pin = bubble_id_for_entry;
                                let inner_el: AnyElement = if let Some(pinned_session) = card_session_for_content.clone() {
                                    let b_card_cp = b_cp.clone();
                                    let b_card_ps = b_ps.clone();
                                    let sess_for_ev = pinned_session.clone();
                                    let sess_for_ev_v = pinned_session.clone();
                                    let b_ev_v = b_ev.clone();
                                    let card_cbs = crate::ui::ui_engine::UiCallbacks {
                                        on_copy: Rc::new(move |txt| {
                                            if b_card_cp.copy_text(&txt) {
                                                flash(t_owned("Copied"));
                                            }
                                        }),
                                        on_paste: Rc::new(move |txt| {
                                            if b_card_ps.paste_text(&txt) {
                                                flash(t_owned("Pasted"));
                                            }
                                        }),
                                        on_speak: Rc::new(move |txt, lang| {
                                            let _ = b_sp.speak_text(&txt, lang.as_deref());
                                        }),
                                        on_audio: Rc::new(move |url| {
                                            let _ = b_au.play_audio_url(&url);
                                        }),
                                        on_open_url: Rc::new(move |url| {
                                            let _ = b_ur.open_external_url(&url);
                                        }),
                                        on_open_settings: Rc::new(move || {
                                            if let Some(ext_id) = b_st.ui_extension_id(bubble_id_pin) {
                                                tab.set(1);
                                                show_st();
                                                open_ext_settings.set(Some(ext_id));
                                            }
                                        }),
                                        on_detach: Rc::new(|| {}),
                                        on_pin: Rc::new(toggle_top),
                                        on_close: Rc::new(close_self),
                                        on_event: Rc::new(move |_ev| {
                                            let _ = &sess_for_ev;
                                            let _ = &b_ev;
                                        }),
                                        on_event_for_view: Rc::new(move |vid, view_gen, source_key, mut ev| {
                                            ev.window_pinned = always_on_top_sig.get_untracked();
                                            let rx = b_ev_v.dispatch_ui_event(
                                                bubble_id_pin,
                                                vid,
                                                view_gen,
                                                source_key,
                                                ev,
                                            );
                                            let s_rx = sess_for_ev_v.clone();
                                            s_rx.owner().run(|| {
                                                spawn(async move {
                                                    while let Ok(msg) = rx.recv().await {
                                                        match msg {
                                                            crate::backend::UiStreamEvent::Envelope(env) => {
                                                                s_rx.apply_envelope(*env);
                                                            }
                                                            crate::backend::UiStreamEvent::Error(err) => {
                                                                flash(SharedString::from(err));
                                                            }
                                                            crate::backend::UiStreamEvent::Done => break,
                                                        }
                                                    }
                                                });
                                            });
                                        }),
                                    };
                                    pinned_ui_session(
                                        state_sig_entry.get_untracked(),
                                        feedback,
                                        always_on_top_sig,
                                        toggle_top,
                                        pinned_session,
                                        card_cbs,
                                        move |payload| {
                                            let ok = match payload {
                                                crate::ui::action_bar::ResultCopyPayload::Text(txt) => {
                                                    b_cp.copy_text(&txt)
                                                }
                                                crate::ui::action_bar::ResultCopyPayload::Image {
                                                    svg,
                                                    data_uri,
                                                    file_path,
                                                    size,
                                                } => b_cp.copy_image(
                                                    svg.as_deref(),
                                                    data_uri.as_deref(),
                                                    file_path.as_deref(),
                                                    size,
                                                ),
                                            };
                                            if ok {
                                                flash(t_owned("Copied"));
                                            }
                                        },
                                        move |txt| {
                                            if b_ps.paste_text(&txt) {
                                                flash(t_owned("Pasted"));
                                            }
                                        },
                                        close_self,
                                    )
                                    .into_element()
                                } else {
                                    dynamic(move || {
                                        let cur_res = state_sig_entry.get();
                                        let b_cp_d = b_cp.clone();
                                        let b_ps_d = b_ps.clone();
                                        pinned_result_bubble(
                                            cur_res,
                                            feedback,
                                            always_on_top_sig,
                                            toggle_top,
                                            move |payload| {
                                                let ok = match payload {
                                                    crate::ui::action_bar::ResultCopyPayload::Text(txt) => {
                                                        b_cp_d.copy_text(&txt)
                                                    }
                                                    crate::ui::action_bar::ResultCopyPayload::Image {
                                                        svg,
                                                        data_uri,
                                                        file_path,
                                                        size,
                                                    } => b_cp_d.copy_image(
                                                        svg.as_deref(),
                                                        data_uri.as_deref(),
                                                        file_path.as_deref(),
                                                        size,
                                                    ),
                                                };
                                                if ok {
                                                    flash(t_owned("Copied"));
                                                }
                                            },
                                            move |txt| {
                                                if b_ps_d.paste_text(&txt) {
                                                    flash(t_owned("Pasted"));
                                                }
                                            },
                                            close_self,
                                        )
                                        .into_element()
                                    })
                                    .into_element()
                                };
                                let inner: AnyElement = if (cur_ui_scale - 1.0).abs() < 0.001 {
                                    inner_el
                                } else if is_resizable {
                                    let zoom_ref = element_ref();
                                    let zoom_ref_scroll = zoom_ref;
                                    scroll()
                                        .element_ref(&zoom_ref)
                                        .w_full()
                                        .h_full()
                                        .scrollbar(nsh_core::ScrollbarSetting::Hidden)
                                        .zoom_range(1.0, 2.0)
                                        .zoom(cur_ui_scale)
                                        .content_offset(point(px(0.0), px(0.0)))
                                        .zoomable(false)
                                        .bounces_zoom(false)
                                        .center_content(false)
                                        .on_scroll(move |ev: &nsh_core::element::ScrollEvent| {
                                            if ev.offset.x.0.abs() > 0.5
                                                || ev.offset.y.0.abs() > 0.5
                                            {
                                                zoom_ref_scroll
                                                    .scroll_to(point(px(0.0), px(0.0)), false);
                                            }
                                        })
                                        .child(
                                            view()
                                                .w(relative(1.0 / cur_ui_scale))
                                                .h(relative(1.0 / cur_ui_scale))
                                                .child(inner_el),
                                        )
                                        .into_element()
                                } else {
                                    scroll()
                                        .w(px((cw * cur_ui_scale).round()))
                                        .h(px((ch * cur_ui_scale).round()))
                                        .scrollbar(nsh_core::ScrollbarSetting::Hidden)
                                        .zoom_range(1.0, 2.0)
                                        .zoom(cur_ui_scale)
                                        .content_offset(point(px(0.0), px(0.0)))
                                        .zoomable(false)
                                        .bounces_zoom(false)
                                        .center_content(false)
                                        .child(inner_el)
                                        .into_element()
                                };
                                let mut root = view()
                                    .relative()
                                    .w_full()
                                    .h_full()
                                    .flex_1()
                                    .items_center()
                                    .justify_center()
                                    .pl(px(crate::ui::action_bar::BAR_PAD_X))
                                    .pr(px(crate::ui::action_bar::BAR_PAD_X))
                                    .pt(px(crate::ui::action_bar::BAR_PAD_TOP))
                                    .pb(px(crate::ui::action_bar::BAR_PAD_BOTTOM))
                                    .child(inner);
                                if is_resizable {
                                    root = root.children(frameless_resize_handles());
                                }
                                root
                            }),
                    )
                });
                if let Some(wr) = opened {
                    if !initial_on_top {
                        wr.focus();
                        if !auto_dismiss {
                            let wr_norm = wr.clone();
                            owner_pin.run(|| {
                                spawn(async move {
                                    timer(Duration::from_millis(60)).await;
                                    if !always_on_top_sig.get_untracked() {
                                        let mut attrs = WindowAttributes::default();
                                        attrs.level = Some(WindowLevel::Normal);
                                        wr_norm.set(attrs);
                                    }
                                });
                            });
                        }
                        #[cfg(not(target_os = "macos"))]
                        if auto_dismiss {
                            let wr_blur = wr.clone();
                            let top_blur = always_on_top_sig;
                            owner_pin.run(|| {
                                spawn(async move {
                                    timer(Duration::from_millis(180)).await;
                                    let still_open = pinned_windows
                                        .try_with(|wins| wins.iter().any(|e| e.pin_id == pin_id))
                                        .unwrap_or(false);
                                    if still_open && !top_blur.get_untracked() {
                                        let mut attrs = WindowAttributes::default();
                                        attrs.close_on_blur = Some(true);
                                        wr_blur.set(attrs);
                                    }
                                });
                            });
                        }
                    }
                    if bubble_id_for_entry != 0 && card_session_entry.is_some() {
                        b_pin.set_ui_pinned_alive(bubble_id_for_entry, true);
                    }
                    let _ = pinned_windows.try_with(|wins| {
                        wins.push(DetachedBubbleEntry {
                            pin_id,
                            bubble_id: bubble_id_for_entry,
                            extension_id: entry_ext_id,
                            command_id: entry_cmd_id,
                            win: wr,
                            state_sig: state_sig_entry,
                            ui_session: card_session_entry,
                            always_on_top: always_on_top_sig,
                            auto_dismiss,
                        });
                    });
                }
            },
        )
    };
    open_detached_bubble
}
