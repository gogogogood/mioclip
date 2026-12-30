//! Linux selection capture engine: zero-perturbation `PRIMARY` selection first, then guarded `CLIPBOARD` fallback.

#[path = "clipboard.rs"]
pub mod clipboard;
#[path = "../capture/text.rs"]
pub mod text;

use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::hook::gesture::{Trigger, TriggerKind};
use crate::manifest::{CompiledRules, EditablePolicy};
use crate::rules::AppCaptureMode;
use crate::types::{CaptureMethod, Place, Point, PosLevel, Rect, Selection};
use crate::win;

pub struct Engine {
    clipboard_enabled: bool,
    rules: Arc<CompiledRules>,
}

impl Engine {
    pub fn new() -> Self {
        Self {
            clipboard_enabled: false,
            rules: Arc::new(CompiledRules::default()),
        }
    }

    pub fn set_clipboard_enabled(&mut self, enabled: bool) {
        self.clipboard_enabled = enabled;
    }

    pub fn set_app_rules(&mut self, rules: Vec<crate::rules::AppRule>) {
        self.rules = Arc::new(CompiledRules::from_local(&rules, &[]));
    }

    pub fn set_compiled_rules(&mut self, rules: Arc<CompiledRules>) {
        self.rules = rules;
    }

    pub fn capture(&self, trigger: &Trigger, triggered_by_user: bool) -> Option<Selection> {
        let hwnd = win::foreground_window().unwrap_or_default();
        let trigger_hwnd = win::to_hwnd(trigger.hwnd);

        let is_own_window =
            win::is_current_process_window(hwnd) || win::is_current_process_window(trigger_hwnd);
        let allow_tutorial_own = crate::tutorial_allow_own_window() && is_own_window;
        if !triggered_by_user && is_own_window && !allow_tutorial_own {
            tracing::debug!("gesture inside MioClip's own window; ignoring");
            return None;
        }

        let process = win::process_name(hwnd).unwrap_or_default();
        let is_ibeam =
            win::is_cursor_ibeam(trigger.down_cursor) || win::is_cursor_ibeam(trigger.up_cursor);

        // Pure-memory onboarding fast path: avoid synthetic Ctrl+C or clipboard side effects.
        if allow_tutorial_own {
            let win_rect = win::window_rect(if !hwnd.is_invalid() {
                hwnd
            } else {
                trigger_hwnd
            });
            let scale = win::monitor_scale((trigger.mouse_end.x, trigger.mouse_end.y), hwnd.0);
            let in_practice_zone =
                tutorial_gesture_in_practice_zone(win_rect, trigger.mouse_start, scale);
            if trigger.kind == TriggerKind::Hold {
                if !(is_ibeam || in_practice_zone) {
                    return None;
                }
                return Some(Selection {
                    text: String::new(),
                    html: None,
                    deferred: false,
                    method: CaptureMethod::None,
                    pos_level: PosLevel::MouseSingle,
                    mouse_start: trigger.mouse_start,
                    mouse_end: trigger.mouse_end,
                    process,
                    hwnd: hwnd.0,
                    trigger_kind: Some(TriggerKind::Hold),
                    is_editable: true,
                    prefer_place: None,
                    ..Default::default()
                });
            }
            if !(is_ibeam || trigger.saw_ibeam || in_practice_zone) {
                return None;
            }
            return Some(Selection {
                text: String::new(),
                html: None,
                deferred: true,
                method: CaptureMethod::None,
                pos_level: trigger.fallback_pos_level,
                mouse_start: trigger.mouse_start,
                mouse_end: trigger.mouse_end,
                process,
                hwnd: hwnd.0,
                trigger_kind: Some(trigger.kind),
                is_editable: false,
                prefer_place: None,
                ..Default::default()
            });
        }

        let fg_snap = win::window_snapshot(hwnd, Some(&process));
        let trigger_snap = (!trigger_hwnd.is_invalid() && trigger_hwnd != hwnd)
            .then(|| win::window_snapshot(trigger_hwnd, None));
        let point_hwnd = {
            let (hit, is_overlay) = win::hit_test_window(trigger.mouse_end);
            if is_overlay {
                win::to_hwnd(win::OVERLAY_WINDOW_TOKEN)
            } else {
                win::to_hwnd(hit)
            }
        };
        let point_snap = (!point_hwnd.is_invalid() && point_hwnd != hwnd)
            .then(|| win::window_snapshot(point_hwnd, None));
        let start_hwnd = {
            let (hit, is_overlay) = win::hit_test_window(trigger.mouse_start);
            if is_overlay {
                win::to_hwnd(win::OVERLAY_WINDOW_TOKEN)
            } else {
                win::to_hwnd(hit)
            }
        };
        let start_snap = if start_hwnd == point_hwnd {
            point_snap.clone()
        } else {
            (!start_hwnd.is_invalid() && start_hwnd != hwnd)
                .then(|| win::window_snapshot(start_hwnd, None))
        };

        let drag_overshot_window =
            trigger.kind == TriggerKind::Drag && !point_hwnd.is_invalid() && point_hwnd != hwnd;
        let effective_point_snap = if drag_overshot_window {
            start_snap.as_ref()
        } else {
            point_snap.as_ref()
        };

        let profile = self.rules.resolve_capture_profile(
            &fg_snap,
            trigger_snap.as_ref(),
            effective_point_snap,
            start_snap.as_ref(),
            effective_point_snap,
        );

        if !triggered_by_user && !is_ibeam {
            if win::is_desktop_or_panel_window(hwnd)
                || (!start_hwnd.is_invalid() && win::is_desktop_or_panel_window(start_hwnd))
                || (!drag_overshot_window
                    && !point_hwnd.is_invalid()
                    && win::is_desktop_or_panel_window(point_hwnd))
                || (!trigger_hwnd.is_invalid() && win::is_desktop_or_panel_window(trigger_hwnd))
            {
                tracing::debug!(process = %process, "gesture on Linux desktop/panel with non-IBeam cursor; ignoring");
                return None;
            }
            if !trigger.saw_ibeam && profile.suppress_non_ibeam {
                return None;
            }
            if !profile.client_insets.is_zero()
                && (!win::is_point_inside_client_insets(
                    hwnd,
                    trigger.mouse_start,
                    profile.client_insets,
                ) || (trigger.kind != TriggerKind::Drag
                    && !win::is_point_inside_client_insets(
                        hwnd,
                        trigger.mouse_end,
                        profile.client_insets,
                    )))
            {
                return None;
            }
        }

        if !triggered_by_user && profile.is_trigger_disabled(trigger.kind) {
            return None;
        }
        if !triggered_by_user && profile.mode == Some(AppCaptureMode::Disabled) {
            return None;
        }
        if !profile.uia_skip
            && crate::linux::atspi::recent_password_event(Duration::from_millis(600))
        {
            tracing::debug!(process = %process, "blocked password field via AT-SPI2");
            return None;
        }

        let prefer_place = match profile.prefer_place {
            crate::manifest::BarPlacePolicy::Below => Some(Place::Below),
            crate::manifest::BarPlacePolicy::Above => Some(Place::Above),
            _ => None,
        };

        let is_editable = match profile.editable {
            EditablePolicy::Never => false,
            EditablePolicy::Always => true,
            _ => is_ibeam || trigger.saw_ibeam,
        };

        if trigger.kind == TriggerKind::Hold {
            if !is_editable {
                return None;
            }
            return Some(Selection {
                text: String::new(),
                html: None,
                deferred: false,
                method: CaptureMethod::None,
                pos_level: PosLevel::MouseSingle,
                mouse_start: trigger.mouse_start,
                mouse_end: trigger.mouse_end,
                process,
                hwnd: hwnd.0,
                trigger_kind: Some(TriggerKind::Hold),
                is_editable: true,
                prefer_place,
                ..Default::default()
            });
        }

        // Tier 0: AT-SPI2 zero-perturbation selection with real EDITABLE and geometry.
        if !profile.uia_skip
            && crate::linux::atspi::is_available()
            && let Some(atspi_sel) = capture_via_atspi(triggered_by_user)
        {
            let cleaned = text::clean(&atspi_sel.text);
            if text::is_meaningful(&cleaned) {
                let sel_editable = match profile.editable {
                    EditablePolicy::Never => false,
                    EditablePolicy::Always => true,
                    _ => atspi_sel.is_editable,
                };
                let scale = win::monitor_scale((trigger.mouse_end.x, trigger.mouse_end.y), hwnd.0);
                let (pos_level, start_top, start_bottom, end_top, end_bottom) =
                    if let Some((st, sb, et, eb)) = crate::linux::atspi::resolve_selection_corners(
                        atspi_sel.start_rect,
                        atspi_sel.end_rect,
                        trigger.mouse_start,
                        trigger.mouse_end,
                        scale,
                        !triggered_by_user,
                    ) {
                        (PosLevel::SelFull, st, sb, et, eb)
                    } else {
                        if atspi_sel.start_rect.is_some() || atspi_sel.end_rect.is_some() {
                            tracing::debug!(
                                process = %process,
                                scale,
                                start_rect = ?atspi_sel.start_rect,
                                end_rect = ?atspi_sel.end_rect,
                                mouse_start = ?trigger.mouse_start,
                                mouse_end = ?trigger.mouse_end,
                                fallback = ?trigger.fallback_pos_level,
                                "rejected AT-SPI2 selection geometry; falling back to mouse coords"
                            );
                        }
                        (
                            trigger.fallback_pos_level,
                            Point::default(),
                            Point::default(),
                            Point::default(),
                            Point::default(),
                        )
                    };
                return Some(Selection {
                    text: cleaned,
                    html: None,
                    deferred: false,
                    method: CaptureMethod::UiAutomation,
                    pos_level,
                    start_top,
                    start_bottom,
                    end_top,
                    end_bottom,
                    mouse_start: trigger.mouse_start,
                    mouse_end: trigger.mouse_end,
                    process,
                    hwnd: hwnd.0,
                    trigger_kind: Some(trigger.kind),
                    is_editable: sel_editable,
                    prefer_place,
                    ..Default::default()
                });
            }
        }

        // Tier 1: zero-perturbation PRIMARY selection.
        if let Some((raw_text, html)) = capture_via_primary(triggered_by_user) {
            let cleaned = text::clean(&raw_text);
            if text::is_meaningful(&cleaned) {
                return Some(Selection {
                    text: cleaned,
                    html,
                    deferred: false,
                    method: CaptureMethod::UiAutomation,
                    pos_level: trigger.fallback_pos_level,
                    mouse_start: trigger.mouse_start,
                    mouse_end: trigger.mouse_end,
                    process,
                    hwnd: hwnd.0,
                    trigger_kind: Some(trigger.kind),
                    is_editable,
                    prefer_place,
                    ..Default::default()
                });
            }
        }

        // Tier 2: auto-copy detection or guarded CLIPBOARD fallback.
        let auto_copied = trigger.clipboard_sequence != 0
            && clipboard::change_count() != trigger.clipboard_sequence;
        let allow_fallback = triggered_by_user
            || auto_copied
            || ((self.clipboard_enabled || profile.mode == Some(AppCaptureMode::Aggressive))
                && profile.mode != Some(AppCaptureMode::PureUia)
                && (is_ibeam || trigger.saw_ibeam || trigger.kind == TriggerKind::DoubleClick));

        if !allow_fallback {
            return None;
        }

        let (raw_text, html) =
            clipboard::capture_via_clipboard(profile.copy_shortcut, trigger.clipboard_sequence)?;
        let cleaned = text::clean(&raw_text);
        if !text::is_meaningful(&cleaned) {
            return None;
        }

        Some(Selection {
            text: cleaned,
            html,
            deferred: false,
            method: CaptureMethod::Clipboard,
            pos_level: trigger.fallback_pos_level,
            mouse_start: trigger.mouse_start,
            mouse_end: trigger.mouse_end,
            process,
            hwnd: hwnd.0,
            trigger_kind: Some(trigger.kind),
            is_editable,
            prefer_place,
            ..Default::default()
        })
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

fn capture_via_atspi(triggered_by_user: bool) -> Option<crate::linux::atspi::AtspiSelection> {
    use crate::linux::atspi;
    const MAX_AGE: Duration = Duration::from_secs(2);
    const PASSWORD_WINDOW: Duration = Duration::from_millis(600);
    const IDLE_TIMEOUT: Duration = Duration::from_millis(45);
    const ACTIVE_TIMEOUT: Duration = Duration::from_millis(220);
    const POST_RELEASE_GRACE: Duration = Duration::from_millis(25);

    if triggered_by_user {
        return atspi::latest_selection_if_fresh(None, MAX_AGE);
    }

    let (down_seq, _up_seq) = crate::linux::hook::gesture_atspi_seq_pair();
    let down_sig = crate::linux::hook::gesture_atspi_signal_seq();
    let now = Instant::now();
    let idle_deadline = now + IDLE_TIMEOUT;
    let active_deadline = now + ACTIVE_TIMEOUT;
    let post_release_grace = now + POST_RELEASE_GRACE;
    loop {
        if atspi::recent_password_event(PASSWORD_WINDOW) {
            return None;
        }
        let sig_seen = atspi::signal_sequence() != down_sig;
        let pending = atspi::has_pending_signals();
        let has_snapshot = atspi::sequence() != down_seq;
        let current = Instant::now();
        let deadline = if sig_seen || has_snapshot {
            active_deadline
        } else {
            idle_deadline
        };
        if current >= deadline {
            break;
        }
        if has_snapshot && !pending && current >= post_release_grace {
            break;
        }
        sleep(Duration::from_millis(5));
    }
    if atspi::recent_password_event(PASSWORD_WINDOW) {
        return None;
    }
    atspi::latest_selection_if_fresh(Some(down_seq), MAX_AGE)
}

fn capture_via_primary(triggered_by_user: bool) -> Option<(String, Option<String>)> {
    if triggered_by_user {
        let raw = clipboard::read_primary_text()?;
        return text::is_meaningful(&text::clean(&raw))
            .then(|| (raw, clipboard::read_primary_html()));
    }

    let (down_seq, up_seq) = crate::linux::hook::gesture_primary_seq_pair();
    let mut changed = up_seq != down_seq;
    if !changed {
        let deadline = Instant::now() + Duration::from_millis(45);
        while Instant::now() < deadline {
            if clipboard::primary_change_count() != down_seq {
                changed = true;
                break;
            }
            sleep(Duration::from_millis(5));
        }
    }
    if !changed {
        return None;
    }

    let raw = clipboard::read_primary_text()?;
    text::is_meaningful(&text::clean(&raw)).then(|| (raw, clipboard::read_primary_html()))
}

pub fn fetch_deferred_selection_with_shortcut(
    _staged_write_ms: Option<u32>,
    copy_shortcut: crate::manifest::CopyShortcut,
) -> Option<(String, Option<String>)> {
    clipboard::capture_via_clipboard(copy_shortcut, 0)
}

fn tutorial_gesture_in_practice_zone(win_rect: Rect, point: Point, scale: f64) -> bool {
    if win_rect.right <= win_rect.left || win_rect.bottom <= win_rect.top {
        return true;
    }
    let scale = scale.max(1.0);
    let top_margin = (44.0 * scale).round() as i32;
    let bottom_margin = (56.0 * scale).round() as i32;
    point.y >= win_rect.top + top_margin && point.y <= win_rect.bottom - bottom_margin
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tutorial_practice_zone_excludes_header_and_footer_with_scale() {
        let rect = Rect {
            left: 100,
            top: 200,
            right: 800,
            bottom: 700,
        };
        assert!(!tutorial_gesture_in_practice_zone(
            rect,
            Point::new(300, 220),
            1.0
        ));
        assert!(!tutorial_gesture_in_practice_zone(
            rect,
            Point::new(300, 680),
            1.0
        ));
        assert!(tutorial_gesture_in_practice_zone(
            rect,
            Point::new(300, 420),
            1.0
        ));

        // Scaled margins at 2x HiDPI: top 88px (288), bottom 112px (588).
        assert!(!tutorial_gesture_in_practice_zone(
            rect,
            Point::new(300, 270),
            2.0
        ));
        assert!(!tutorial_gesture_in_practice_zone(
            rect,
            Point::new(300, 610),
            2.0
        ));
        assert!(tutorial_gesture_in_practice_zone(
            rect,
            Point::new(300, 420),
            2.0
        ));

        // Empty/unknown rect falls back to allowing the onboarding gesture.
        assert!(tutorial_gesture_in_practice_zone(
            Rect::default(),
            Point::new(10, 10),
            1.0
        ));
    }
}
