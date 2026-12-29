//! Shell configuration, toolbar event parsing, bubble geometry, and OS helpers.

use super::*;

pub struct ShellConfig {
    pub backend: Rc<dyn AppBackend>,
    pub updater_driver: Arc<dyn UpdateDriver>,
    pub initial_tab: usize,
    pub headless_mode: bool,
    pub check_ext_updates_on_startup: bool,
}

type SnapshotEnvKey = (u8, Option<String>, u8, String, String, u8);

pub(super) fn apply_snapshot_env(snap: &AppSnapshot) {
    thread_local! {
        static LAST_ENV: RefCell<Option<SnapshotEnvKey>> = const { RefCell::new(None) };
    }
    let next_key = (
        snap.language,
        snap.language_code.clone(),
        snap.appearance,
        snap.material.clone(),
        snap.accent.clone(),
        snap.ui_scale,
    );
    let changed = LAST_ENV.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if borrow.as_ref() == Some(&next_key) {
            false
        } else {
            *borrow = Some(next_key);
            true
        }
    });
    if changed {
        apply_appearance(
            snap.language,
            snap.language_code.as_deref(),
            snap.appearance,
            &snap.material,
            &snap.accent,
        );
        crate::ui::surface::set_ui_scale(snap.ui_scale);
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum ToolbarEvent {
    Empty,
    Hide,
    Show(ActionBarState),
    Result(Box<ResultBubbleState>),
    UiEnvelope(Box<mioclip_exec::ui::UiEnvelope>),
    InstallSnippet(String),
    OpenSettings(String),
}

pub(super) fn localize_menu_entries(entries: &mut [crate::backend::MenuEntry]) {
    for entry in entries {
        entry.title = t(&entry.title);
        if !entry.children.is_empty() {
            localize_menu_entries(&mut entry.children);
        }
    }
}

pub(crate) fn parse_toolbar_event(raw: &str) -> ToolbarEvent {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ToolbarEvent::Empty;
    }
    if trimmed == "hide" || trimmed == "null" || trimmed == "\"hide\"" {
        return ToolbarEvent::Hide;
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return ToolbarEvent::Empty;
    };
    match val.get("kind").and_then(|v| v.as_str()) {
        Some("installSnippet") => match val.get("snippet").and_then(|v| v.as_str()) {
            Some(snip) => ToolbarEvent::InstallSnippet(snip.to_owned()),
            None => ToolbarEvent::Empty,
        },
        Some("open-settings") => match val.get("extensionId").and_then(|v| v.as_str()) {
            Some(ext_id) => ToolbarEvent::OpenSettings(ext_id.to_owned()),
            None => ToolbarEvent::Empty,
        },
        Some("result") => {
            let Ok(res) = serde_json::from_value::<ResultPayload>(val) else {
                return ToolbarEvent::Empty;
            };
            ToolbarEvent::Result(Box::new(ResultBubbleState {
                x: res.x,
                y: res.y,
                rev: res.rev,
                place: BarPlace::parse(res.place.as_deref()),
                text: res.text,
                ok: res.ok,
                pastable: res.pastable,
                large: res.large,
                preview: res.preview,
                image_svg: res.image_svg,
                image_data_uri: res.image_data_uri,
                image_file_path: res.image_file_path,
                image_size: res
                    .image_width
                    .zip(res.image_height)
                    .map(|(w, h)| (w as f32, h as f32)),
                bubble_id: res.bubble_id,
                window: res.window,
                ui_doc: res.ui_doc,
                work_area: res.work_area,
            }))
        }
        _ => {
            let Ok(payload) = serde_json::from_value::<BarPayload>(val) else {
                return ToolbarEvent::Empty;
            };
            ToolbarEvent::Show(ActionBarState {
                x: payload.x,
                y: payload.y,
                rev: payload.rev,
                place: BarPlace::parse(payload.place.as_deref()),
                labels: payload.labels,
                work_area: payload.work_area,
            })
        }
    }
}

pub(crate) fn result_bubble_frame_scaled(
    state: &ResultBubbleState,
    bar_size: u8,
    ui_scale: f32,
) -> (f32, f32, f32, f32) {
    result_bubble_frame_scaled_for(state, bar_size, ui_scale, false)
}

pub(crate) fn clamp_bubble_origin(
    mut win_x: f32,
    mut win_y: f32,
    total_w: f32,
    total_h: f32,
    work_area: Option<[f32; 4]>,
) -> (f32, f32) {
    if let Some([wl, wt, wr, wb]) = work_area {
        const MARGIN: f32 = 12.0;
        let min_win_x = wl + MARGIN - BAR_PAD_X;
        let max_win_x = wr - MARGIN - total_w + BAR_PAD_X;
        if max_win_x >= min_win_x {
            win_x = win_x.clamp(min_win_x, max_win_x);
        } else {
            win_x = min_win_x;
        }
        let min_win_y = wt + MARGIN - BAR_PAD_TOP;
        let max_win_y = wb - MARGIN - total_h + BAR_PAD_BOTTOM;
        if max_win_y >= min_win_y {
            win_y = win_y.clamp(min_win_y, max_win_y);
        } else {
            win_y = min_win_y;
        }
    }
    (win_x, win_y)
}

pub(crate) fn result_bubble_frame_scaled_for(
    state: &ResultBubbleState,
    bar_size: u8,
    ui_scale: f32,
    detached: bool,
) -> (f32, f32, f32, f32) {
    let (raw_w, raw_h) = result_bubble_size_for(state, detached);
    let card_w = (raw_w * ui_scale).round();
    let card_h = (raw_h * ui_scale).round();
    let mut total_w = (card_w + BAR_PAD_X * 2.0).max(CONFIRM_PILL_MIN_WIDTH + BAR_PAD_X * 2.0);
    let mut total_h = card_h + BAR_PAD_TOP + BAR_PAD_BOTTOM;
    if detached && state.window.is_resizable() {
        let min_w =
            (state.window.min_width.unwrap_or(300) as f32 * ui_scale).round() + BAR_PAD_X * 2.0;
        let min_h = (state.window.min_height.unwrap_or(200) as f32 * ui_scale).round()
            + BAR_PAD_TOP
            + BAR_PAD_BOTTOM;
        total_w = total_w.max(min_w);
        total_h = total_h.max(min_h);
    }
    if state.large
        && let Some([wl, wt, wr, wb]) = state.work_area
    {
        let cx = (wl + wr) / 2.0;
        let cy = (wt + wb) / 2.0;
        return (
            (cx - total_w / 2.0).round(),
            (cy - total_h / 2.0).round(),
            total_w,
            total_h,
        );
    }
    let bar_h = BarMetrics::for_size_scaled(bar_size, ui_scale).bar_h;
    let win_x = (state.x - (total_w as f64 / 2.0)).round() as f32;
    let anchor_y = if state.place == BarPlace::Above {
        state.y - (card_h - bar_h) as f64
    } else {
        state.y
    };
    let win_y = (anchor_y - BAR_PAD_TOP as f64).round() as f32;
    let (win_x, win_y) = clamp_bubble_origin(win_x, win_y, total_w, total_h, state.work_area);
    (win_x, win_y, total_w, total_h)
}

#[cfg(test)]
pub(crate) fn result_bubble_frame_for(
    state: &ResultBubbleState,
    bar_size: u8,
) -> (f32, f32, f32, f32) {
    result_bubble_frame_scaled(state, bar_size, 1.0)
}

#[cfg(test)]
pub(crate) fn result_bubble_frame(state: &ResultBubbleState) -> (f32, f32, f32, f32) {
    result_bubble_frame_for(state, 1)
}

#[cfg(test)]
pub(crate) fn selection_bar_frame(state: &ActionBarState) -> (f32, f32, f32, f32) {
    let total_w = (crate::ui::action_bar::bar_width(&state.labels) + BAR_PAD_X * 2.0)
        .max(CONFIRM_PILL_MIN_WIDTH + BAR_PAD_X * 2.0);
    let total_h = crate::ui::action_bar::BAR_HEIGHT + BAR_PAD_TOP + BAR_PAD_BOTTOM;
    let win_x = (state.x - (total_w as f64 / 2.0)).round() as f32;
    let win_y = (state.y - BAR_PAD_TOP as f64).round() as f32;
    (win_x, win_y, total_w, total_h)
}

/// Persistent macOS warning banner shown while Accessibility permission is missing.
pub(super) fn accessibility_permission_banner(
    visible: Signal<bool>,
    on_open_settings: Rc<dyn Fn()>,
    on_reset_permission: Rc<dyn Fn()>,
) -> impl IntoElement {
    when(
        move || visible.get(),
        move || {
            let on_open = Rc::clone(&on_open_settings);
            let on_reset = Rc::clone(&on_reset_permission);
            view()
                .test_id("ax-permission-banner")
                .flex_row()
                .items_center()
                .gap(px(12.0))
                .px(px(14.0))
                .py(px(11.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(move || {
                    theme()
                        .color("warning")
                        .unwrap_or_else(|| theme().primary)
                        .opacity(0.30)
                })
                .bg(move || {
                    theme()
                        .color("warning")
                        .unwrap_or_else(|| theme().primary)
                        .opacity(0.09)
                })
                .child(
                    view()
                        .w(px(32.0))
                        .h(px(32.0))
                        .rounded(px(8.0))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .bg(move || {
                            theme()
                                .color("warning")
                                .unwrap_or_else(|| theme().primary)
                                .opacity(0.14)
                        })
                        .child(icon(IconName::ShieldAlert, 16.0, 2.0, move || {
                            theme().color("warning").unwrap_or_else(|| theme().primary)
                        })),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            text(move || t_owned("Accessibility permission required"))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_primary),
                        )
                        .child(
                            text(move || {
                                t_owned("Allow MioClip in System Settings to detect text selections. Takes effect automatically once enabled.")
                            })
                            .text_size(px(12.0))
                            .text_color(text_muted),
                        ),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(
                            button()
                                .test_id("ax-permission-reset-btn")
                                .accessibility_label(move || Some(t_owned("Reset Permission")))
                                .flex_shrink_0()
                                .h(px(30.0))
                                .px(px(10.0))
                                .rounded(px(8.0))
                                .border_1()
                                .border_color(AdaptiveColor::new(
                                    rgb(0x000000).opacity(0.14),
                                    rgb(0xFFFFFF).opacity(0.18),
                                ))
                                .bg(AdaptiveColor::new(
                                    rgb(0xFFFFFF).opacity(0.75),
                                    rgb(0xFFFFFF).opacity(0.08),
                                ))
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .hover(|s| s.opacity(0.88))
                                .active(|s| s.opacity(0.76))
                                .focus_visible(|s| s.border_1().border_color(move || theme().ring))
                                .on_press(move || on_reset())
                                .child(icon(IconName::RotateCcw, 12.5, 2.0, text_primary))
                                .child(
                                    text(move || t_owned("Reset Permission"))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(text_primary),
                                ),
                        )
                        .child(
                            button()
                                .test_id("ax-permission-open-btn")
                                .accessibility_label(move || Some(t_owned("Open Settings")))
                                .flex_shrink_0()
                                .h(px(30.0))
                                .px(px(12.0))
                                .rounded(px(8.0))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .bg(move || theme().primary)
                                .hover(|s| s.opacity(0.90))
                                .active(|s| s.opacity(0.80))
                                .focus_visible(|s| s.border_1().border_color(move || theme().ring))
                                .on_press(move || on_open())
                                .child(
                                    text(move || t_owned("Open Settings"))
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(move || theme().primary_foreground),
                                )
                                .child(icon(IconName::ExternalLink, 12.5, 2.0, move || {
                                    theme().primary_foreground
                                })),
                        ),
                )
        },
    )
}

/// Toggle macOS Dock icon / running dot visibility when hiding to or reopening
/// from the menu bar status item. No-op off macOS or under `Prohibited` policy.
pub(super) fn set_macos_dock_visible(visible: bool) -> bool {
    #[cfg(target_os = "macos")]
    {
        fn apply(mtm: objc2::MainThreadMarker, visible: bool) -> bool {
            use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};

            let app = NSApplication::sharedApplication(mtm);
            let current = app.activationPolicy();
            if current == NSApplicationActivationPolicy::Prohibited {
                return false;
            }
            let target = if visible {
                NSApplicationActivationPolicy::Regular
            } else {
                NSApplicationActivationPolicy::Accessory
            };
            let ok = if current != target {
                app.setActivationPolicy(target)
            } else {
                true
            };
            if visible {
                #[allow(deprecated)]
                app.activateIgnoringOtherApps(true);
            }
            ok
        }

        if let Some(mtm) = objc2::MainThreadMarker::new() {
            return apply(mtm, visible);
        }
        dispatch2::DispatchQueue::main().exec_async(move || {
            if let Some(mtm) = objc2::MainThreadMarker::new() {
                let _ = apply(mtm, visible);
            }
        });
        true
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = visible;
        false
    }
}
