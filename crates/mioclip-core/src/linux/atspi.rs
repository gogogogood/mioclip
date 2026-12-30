//! Pure-Rust AT-SPI2 accessibility tier (`zbus`) for Linux selection capture.
//!
//! Provides zero-perturbation selection reading, password-field protection
//! (`ATSPI_ROLE_PASSWORD_TEXT`), real `EDITABLE` state, character-level selection
//! geometry (`PosLevel::SelFull`), bounded GTK 4 lazy-tree realization, and an
//! optional notifier for Wayland Path C.
//!
//! Everything runs asynchronously off the hook and capture hot paths with strict
//! timeouts; if the session/AT-SPI2 bus is absent (e.g. Xvfb/headless CI),
//! [`is_available`] stays `false` so capture pays zero latency.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use zbus::MatchRule;
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::zvariant::OwnedObjectPath;

use crate::types::{Point, Rect};

const ATSPI_ROLE_PASSWORD_TEXT: u32 = 40;
const ATSPI_STATE_EDITABLE_BIT: u32 = 1 << 7;
const ATSPI_COORD_TYPE_SCREEN: u32 = 0;
const MAX_SELECTION_CHARS: i32 = 32_768;
const METHOD_TIMEOUT: Duration = Duration::from_millis(500);
const GTK_REALIZE_MAX_NODES: usize = 160;
const GTK_REALIZE_BUDGET: Duration = Duration::from_millis(250);
const COALESCE_WINDOW: Duration = Duration::from_millis(20);
const MAX_CHAR_HEIGHT_PX: i32 = 300;
const ATSPI_ROOT: &str = "/org/a11y/atspi/accessible/root";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AtspiSelection {
    pub text: String,
    pub is_editable: bool,
    pub start_rect: Option<Rect>,
    pub end_rect: Option<Rect>,
    pub seq: u64,
    pub updated_at: Instant,
}

#[derive(Debug, Clone)]
enum AtspiSnapshot {
    Selection(AtspiSelection),
    Password,
}

#[derive(Default)]
struct AtspiState {
    latest: Option<AtspiSnapshot>,
    last_password_at: Option<Instant>,
}

impl AtspiState {
    fn record_password(&mut self, now: Instant) {
        self.last_password_at = Some(now);
        self.latest = Some(AtspiSnapshot::Password);
    }

    fn record_selection(&mut self, sel: AtspiSelection) {
        self.latest = Some(AtspiSnapshot::Selection(sel));
    }

    fn clear_selection(&mut self) {
        if matches!(self.latest, Some(AtspiSnapshot::Selection(_))) {
            self.latest = None;
        }
    }

    fn recent_password_event(&self, now: Instant, within: Duration) -> bool {
        self.last_password_at
            .is_some_and(|at| now.saturating_duration_since(at) <= within)
    }

    fn latest_selection_if_fresh(
        &self,
        min_seq_exclusive: Option<u64>,
        max_age: Duration,
        now: Instant,
    ) -> Option<AtspiSelection> {
        let Some(AtspiSnapshot::Selection(sel)) = &self.latest else {
            return None;
        };
        if let Some(min_seq) = min_seq_exclusive
            && sel.seq <= min_seq
        {
            return None;
        }
        if now.saturating_duration_since(sel.updated_at) > max_age {
            return None;
        }
        Some(sel.clone())
    }
}

type WaylandNotifier = SyncSender<(u64, Option<Point>)>;

static STARTED: OnceLock<()> = OnceLock::new();
static AVAILABLE: AtomicBool = AtomicBool::new(false);
static SIGNAL_SEQ: AtomicU64 = AtomicU64::new(0);
static PROCESSED_SIGNAL_SEQ: AtomicU64 = AtomicU64::new(0);
static ATSPI_SEQ: AtomicU64 = AtomicU64::new(0);
static STATE: Mutex<AtspiState> = Mutex::new(AtspiState {
    latest: None,
    last_password_at: None,
});
static WAYLAND_NOTIFY: Mutex<Option<WaylandNotifier>> = Mutex::new(None);

pub(crate) fn ensure_started() {
    if std::env::var_os("MIOCLIP_DISABLE_ATSPI").is_some_and(|v| !v.is_empty()) {
        return;
    }
    STARTED.get_or_init(|| {
        let _ = thread::Builder::new()
            .name("mioclip-atspi".into())
            .stack_size(512 * 1024)
            .spawn(|| {
                if let Err(err) = run_atspi_monitor() {
                    tracing::warn!(error = %err, "AT-SPI2 monitor unavailable; falling back to PRIMARY/CLIPBOARD");
                    AVAILABLE.store(false, Ordering::Release);
                }
            });
    });
}

pub(crate) fn is_available() -> bool {
    AVAILABLE.load(Ordering::Acquire)
}

pub(crate) fn sequence() -> u64 {
    ATSPI_SEQ.load(Ordering::Acquire)
}

pub(crate) fn signal_sequence() -> u64 {
    SIGNAL_SEQ.load(Ordering::Acquire)
}

pub(crate) fn has_pending_signals() -> bool {
    SIGNAL_SEQ.load(Ordering::Acquire) != PROCESSED_SIGNAL_SEQ.load(Ordering::Acquire)
}

#[derive(Default)]
struct PendingSlot {
    pending: Option<(String, String, u64)>,
    closed: bool,
}

impl PendingSlot {
    fn push(&mut self, dest: String, path: String, sig_seq: u64) {
        self.pending = Some((dest, path, sig_seq));
    }

    fn take(&mut self) -> Option<(String, String, u64)> {
        self.pending.take()
    }
}

pub(crate) fn recent_password_event(within: Duration) -> bool {
    let now = Instant::now();
    STATE
        .lock()
        .ok()
        .is_some_and(|st| st.recent_password_event(now, within))
}

pub(crate) fn latest_selection_if_fresh(
    min_seq_exclusive: Option<u64>,
    max_age: Duration,
) -> Option<AtspiSelection> {
    let now = Instant::now();
    STATE
        .lock()
        .ok()
        .and_then(|st| st.latest_selection_if_fresh(min_seq_exclusive, max_age, now))
}

pub(crate) fn set_wayland_notifier(tx: Option<WaylandNotifier>) {
    if let Ok(mut guard) = WAYLAND_NOTIFY.lock() {
        *guard = tx;
    }
}

fn normalize_selection_range(start: i32, end: i32) -> Option<(i32, i32)> {
    let (lo, hi) = (start.min(end), start.max(end));
    if lo < 0 || hi <= lo || hi.saturating_sub(lo) > MAX_SELECTION_CHARS {
        return None;
    }
    Some((lo, hi))
}

fn is_editable_state(states: &[u32]) -> bool {
    states.first().copied().unwrap_or(0) & ATSPI_STATE_EDITABLE_BIT != 0
}

fn is_password_role(role: u32) -> bool {
    role == ATSPI_ROLE_PASSWORD_TEXT
}

fn is_gtk_a11y_path(path: &str) -> bool {
    path.contains("/a11y/") && !path.starts_with("/org/a11y/")
}

fn sanitize_char_rect(x: i32, y: i32, w: i32, h: i32) -> Option<Rect> {
    if w < 0 || h <= 0 || h >= MAX_CHAR_HEIGHT_PX || (x <= 0 && y <= 0) {
        return None;
    }
    Some(Rect {
        left: x,
        top: y,
        right: x.saturating_add(w.max(1)),
        bottom: y.saturating_add(h),
    })
}

pub(crate) fn selection_corners(
    start_rect: Option<Rect>,
    end_rect: Option<Rect>,
) -> Option<(Point, Point, Point, Point)> {
    let (s, e) = match (start_rect, end_rect) {
        (Some(s), Some(e)) => (s, e),
        (Some(r), None) | (None, Some(r)) => (r, r),
        (None, None) => return None,
    };
    Some((
        Point::new(s.left, s.top),
        Point::new(s.left, s.bottom),
        Point::new(e.right, e.top),
        Point::new(e.right, e.bottom),
    ))
}

fn interval_gap(a_lo: i32, a_hi: i32, b_lo: i32, b_hi: i32) -> i32 {
    if a_hi < b_lo {
        b_lo.saturating_sub(a_hi)
    } else if b_hi < a_lo {
        a_lo.saturating_sub(b_hi)
    } else {
        0
    }
}

fn point_interval_gap(p: i32, lo: i32, hi: i32) -> i32 {
    if p < lo {
        lo.saturating_sub(p)
    } else if p > hi {
        p.saturating_sub(hi)
    } else {
        0
    }
}

fn corners_bounds(corners: (Point, Point, Point, Point)) -> (i32, i32, i32, i32) {
    let (st, sb, et, eb) = corners;
    (
        st.x.min(sb.x).min(et.x).min(eb.x),
        st.x.max(sb.x).max(et.x).max(eb.x),
        st.y.min(sb.y).min(et.y).min(eb.y),
        st.y.max(sb.y).max(et.y).max(eb.y),
    )
}

fn scale_corners(
    corners: (Point, Point, Point, Point),
    scale: f64,
) -> (Point, Point, Point, Point) {
    let scale_pt = |p: Point| {
        Point::new(
            (f64::from(p.x) * scale).round() as i32,
            (f64::from(p.y) * scale).round() as i32,
        )
    };
    (
        scale_pt(corners.0),
        scale_pt(corners.1),
        scale_pt(corners.2),
        scale_pt(corners.3),
    )
}

/// Validates AT-SPI2 character extents against X11 mouse coordinates and corrects
/// logical-DIP vs physical-pixel HiDPI mismatches when `scale > 1.05`.
pub(crate) fn resolve_selection_corners(
    start_rect: Option<Rect>,
    end_rect: Option<Rect>,
    mouse_start: Point,
    mouse_end: Point,
    scale: f64,
    validate_against_mouse: bool,
) -> Option<(Point, Point, Point, Point)> {
    let raw = selection_corners(start_rect, end_rect)?;
    if !validate_against_mouse || (mouse_start == Point::default() && mouse_end == Point::default())
    {
        return Some(raw);
    }

    let scale = scale.clamp(1.0, 4.0);
    let m_left = mouse_start.x.min(mouse_end.x);
    let m_right = mouse_start.x.max(mouse_end.x);
    let m_top = mouse_start.y.min(mouse_end.y);
    let m_bottom = mouse_start.y.max(mouse_end.y);

    let score_candidate = |corners: (Point, Point, Point, Point)| {
        let (sel_left, sel_right, sel_top, sel_bottom) = corners_bounds(corners);
        let dx_span = interval_gap(sel_left, sel_right, m_left, m_right);
        let dy_span = interval_gap(sel_top, sel_bottom, m_top, m_bottom);
        let dy_end = point_interval_gap(mouse_end.y, sel_top, sel_bottom);
        let score = i64::from(dy_span) * 4 + i64::from(dy_end) * 4 + i64::from(dx_span);
        (
            score,
            dx_span,
            dy_span,
            dy_end,
            (sel_bottom - sel_top).max(0),
        )
    };

    let raw_eval = score_candidate(raw);
    let (chosen, (_score, dx_span, dy_span, dy_end, sel_h)) = if scale > 1.05 {
        let scaled = scale_corners(raw, scale);
        let scaled_eval = score_candidate(scaled);
        if scaled_eval.0 < raw_eval.0 {
            (scaled, scaled_eval)
        } else {
            (raw, raw_eval)
        }
    } else {
        (raw, raw_eval)
    };

    let max_dy = (64.0 * scale).round() as i32;
    let max_dx = (180.0 * scale).round() as i32;
    let mouse_h = (m_bottom - m_top).max(0);
    if dy_span > max_dy
        || dy_end > max_dy
        || dx_span > max_dx
        || (mouse_h < (32.0 * scale).round() as i32 && sel_h > (160.0 * scale).round() as i32)
    {
        return None;
    }
    Some(chosen)
}

type A11yNode = (String, OwnedObjectPath);
type CacheAddEntry = (
    A11yNode,
    A11yNode,
    A11yNode,
    i32,
    i32,
    Vec<String>,
    String,
    u32,
    String,
    Vec<u32>,
);

fn run_atspi_monitor() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let session = Connection::session()?;
    let bus_proxy = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")?;
    let address: String = bus_proxy.call("GetAddress", &())?;
    let bus = zbus::blocking::connection::Builder::address(address.as_str())?
        .method_timeout(METHOD_TIMEOUT)
        .build()?;

    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.a11y.atspi.Event.Object")?
        .member("TextSelectionChanged")?
        .build();
    let events = MessageIterator::for_match_rule(rule, &bus, Some(256))?;

    let registry = Proxy::new(
        &bus,
        "org.a11y.atspi.Registry",
        "/org/a11y/atspi/registry",
        "org.a11y.atspi.Registry",
    )?;
    let _: () = registry.call(
        "RegisterEvent",
        &("object:text-selection-changed", Vec::<String>::new(), ""),
    )?;

    AVAILABLE.store(true, Ordering::Release);
    tracing::info!("AT-SPI2 selection monitor active");

    let gtk_bus = bus.clone();
    let _ = thread::Builder::new()
        .name("mioclip-atspi-gtk".into())
        .stack_size(384 * 1024)
        .spawn(move || {
            if let Err(err) = run_gtk_realizer(gtk_bus) {
                tracing::debug!(error = %err, "AT-SPI2 GTK lazy-tree realizer stopped");
            }
        });

    let slot = Arc::new((Mutex::new(PendingSlot::default()), Condvar::new()));
    let worker_slot = Arc::clone(&slot);
    let worker_bus = bus.clone();
    let _ = thread::Builder::new()
        .name("mioclip-atspi-worker".into())
        .stack_size(384 * 1024)
        .spawn(move || {
            let (lock, cvar) = &*worker_slot;
            loop {
                let (mut dest, mut path, mut sig_seq) = {
                    let mut guard = match lock.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    while guard.pending.is_none() && !guard.closed {
                        guard = match cvar.wait(guard) {
                            Ok(g) => g,
                            Err(e) => e.into_inner(),
                        };
                    }
                    let Some(item) = guard.take() else {
                        return;
                    };
                    item
                };

                // Coalesce bursty drag updates with latest-wins semantics so the worker
                // never lags behind on a queue and capture waits for the final signal.
                loop {
                    let mut guard = match lock.lock() {
                        Ok(g) => g,
                        Err(e) => e.into_inner(),
                    };
                    if let Some((next_dest, next_path, next_seq)) = guard.take() {
                        dest = next_dest;
                        path = next_path;
                        sig_seq = next_seq;
                        continue;
                    }
                    if guard.closed {
                        break;
                    }
                    let (mut next_guard, timeout) = match cvar.wait_timeout(guard, COALESCE_WINDOW)
                    {
                        Ok(res) => res,
                        Err(e) => e.into_inner(),
                    };
                    if let Some((next_dest, next_path, next_seq)) = next_guard.take() {
                        dest = next_dest;
                        path = next_path;
                        sig_seq = next_seq;
                        continue;
                    }
                    if timeout.timed_out() || next_guard.closed {
                        break;
                    }
                }

                query_selection(&worker_bus, &dest, &path);
                PROCESSED_SIGNAL_SEQ.store(sig_seq, Ordering::Release);
            }
        });

    for msg_res in events {
        let msg = msg_res?;
        let header = msg.header();
        if let (Some(sender), Some(path)) = (header.sender(), header.path()) {
            let sig_seq = SIGNAL_SEQ.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
            let (lock, cvar) = &*slot;
            if let Ok(mut guard) = lock.lock() {
                guard.push(sender.to_string(), path.to_string(), sig_seq);
                cvar.notify_one();
            }
        }
    }

    if let Ok(mut guard) = slot.0.lock() {
        guard.closed = true;
        slot.1.notify_one();
    }
    AVAILABLE.store(false, Ordering::Release);
    Ok(())
}

fn query_selection(bus: &Connection, dest: &str, path: &str) {
    let Ok(accessible) = Proxy::new(bus, dest, path, "org.a11y.atspi.Accessible") else {
        tracing::debug!(dest, path, "AT-SPI2 Accessible proxy failed");
        return;
    };
    let role = match accessible.call::<_, _, u32>("GetRole", &()) {
        Ok(r) => r,
        Err(err) => {
            tracing::debug!(dest, path, error = %err, "AT-SPI2 GetRole failed");
            return;
        }
    };
    // Never call GetText on password fields.
    if is_password_role(role) {
        tracing::debug!(
            dest,
            path,
            role,
            "AT-SPI2 detected password field; skipping GetText"
        );
        ATSPI_SEQ.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut st) = STATE.lock() {
            st.record_password(Instant::now());
        }
        return;
    }

    let Ok(text_proxy) = Proxy::new(bus, dest, path, "org.a11y.atspi.Text") else {
        tracing::debug!(dest, path, role, "AT-SPI2 Text proxy failed");
        return;
    };
    let count = match text_proxy.call::<_, _, i32>("GetNSelections", &()) {
        Ok(c) => c,
        Err(err) => {
            tracing::debug!(dest, path, role, error = %err, "AT-SPI2 GetNSelections failed");
            return;
        }
    };
    if count <= 0 {
        tracing::debug!(dest, path, role, count, "AT-SPI2 selection cleared");
        if let Ok(mut st) = STATE.lock() {
            st.clear_selection();
        }
        return;
    }

    let (start, end) = match text_proxy.call::<_, _, (i32, i32)>("GetSelection", &(0i32,)) {
        Ok(pair) => pair,
        Err(err) => {
            tracing::debug!(dest, path, role, error = %err, "AT-SPI2 GetSelection failed");
            return;
        }
    };
    let Some((lo, hi)) = normalize_selection_range(start, end) else {
        tracing::debug!(
            dest,
            path,
            role,
            start,
            end,
            "AT-SPI2 selection range ignored"
        );
        return;
    };

    let text = match text_proxy.call::<_, _, String>("GetText", &(lo, hi)) {
        Ok(t) => t,
        Err(err) => {
            tracing::debug!(dest, path, role, lo, hi, error = %err, "AT-SPI2 GetText failed");
            return;
        }
    };
    if text.trim().is_empty() {
        tracing::debug!(
            dest,
            path,
            role,
            lo,
            hi,
            "AT-SPI2 selection whitespace-only"
        );
        return;
    }

    let is_editable = accessible
        .call::<_, _, Vec<u32>>("GetState", &())
        .map(|states| is_editable_state(&states))
        .unwrap_or(false);

    let start_rect = text_proxy
        .call::<_, _, (i32, i32, i32, i32)>("GetCharacterExtents", &(lo, ATSPI_COORD_TYPE_SCREEN))
        .ok()
        .and_then(|(x, y, w, h)| sanitize_char_rect(x, y, w, h));
    let end_rect = if hi - 1 == lo {
        start_rect
    } else {
        text_proxy
            .call::<_, _, (i32, i32, i32, i32)>(
                "GetCharacterExtents",
                &(hi - 1, ATSPI_COORD_TYPE_SCREEN),
            )
            .ok()
            .and_then(|(x, y, w, h)| sanitize_char_rect(x, y, w, h))
    };

    let anchor_point = end_rect
        .or(start_rect)
        .map(|r| Point::new(r.right, r.bottom));

    let chars = text.chars().count();
    let seq = ATSPI_SEQ.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    tracing::debug!(
        dest,
        path,
        role,
        count,
        is_editable,
        chars,
        ?start_rect,
        ?end_rect,
        seq,
        "AT-SPI2 captured selection"
    );
    let sel = AtspiSelection {
        text,
        is_editable,
        start_rect,
        end_rect,
        seq,
        updated_at: Instant::now(),
    };
    if let Ok(mut st) = STATE.lock() {
        st.record_selection(sel);
    }

    if let Ok(guard) = WAYLAND_NOTIFY.lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.try_send((seq, anchor_point));
    }
}

fn a11y_children(bus: &Connection, dest: &str, path: &str) -> Vec<A11yNode> {
    bus.call_method(
        Some(dest),
        path,
        Some("org.a11y.atspi.Accessible"),
        "GetChildren",
        &(),
    )
    .ok()
    .and_then(|m| m.body().deserialize().ok())
    .unwrap_or_default()
}

/// Bounded BFS to wake GTK 4 lazy accessibility trees so `TextSelectionChanged`
/// fires on the very first selection without ever requesting document text.
fn realize_gtk_window(bus: &Connection, (dest, path): A11yNode) {
    if !is_gtk_a11y_path(&path) {
        return;
    }
    let root_path = path.to_string();
    let mut queue = VecDeque::from([path]);
    let started = Instant::now();
    let mut visited = 0usize;
    for _ in 0..GTK_REALIZE_MAX_NODES {
        let Some(current) = queue.pop_front() else {
            break;
        };
        if started.elapsed() > GTK_REALIZE_BUDGET {
            break;
        }
        visited += 1;
        for (child_dest, child_path) in a11y_children(bus, &dest, &current) {
            if child_dest == dest && is_gtk_a11y_path(&child_path) {
                queue.push_back(child_path);
            }
        }
    }
    tracing::debug!(
        dest,
        root = %root_path,
        visited,
        elapsed_ms = started.elapsed().as_millis() as u64,
        "AT-SPI2 realized GTK lazy tree"
    );
}

fn run_gtk_realizer(bus: Connection) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.a11y.atspi.Cache")?
        .member("AddAccessible")?
        .build();
    let iter = MessageIterator::for_match_rule(rule, &bus, Some(512))?;

    let (tx, rx) = mpsc::sync_channel::<A11yNode>(64);
    let worker_bus = bus.clone();
    let _ = thread::Builder::new()
        .name("mioclip-atspi-gtk-bfs".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            for (dest, path) in a11y_children(&worker_bus, "org.a11y.atspi.Registry", ATSPI_ROOT) {
                for node in a11y_children(&worker_bus, &dest, &path) {
                    realize_gtk_window(&worker_bus, node);
                }
            }
            for node in rx {
                realize_gtk_window(&worker_bus, node);
            }
        });

    for msg_res in iter {
        let Ok(msg) = msg_res else {
            continue;
        };
        let Ok((node, _, parent, _, _, _, _, _, _, _)) = msg.body().deserialize::<CacheAddEntry>()
        else {
            continue;
        };
        if parent.1.as_str() == ATSPI_ROOT
            && is_gtk_a11y_path(&node.1)
            && msg.header().sender().is_some_and(|s| s.as_str() == node.0)
        {
            let _ = tx.try_send(node);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_bounds_selection_ranges() {
        assert_eq!(normalize_selection_range(5, 12), Some((5, 12)));
        assert_eq!(normalize_selection_range(12, 5), Some((5, 12)));
        assert_eq!(normalize_selection_range(0, 1), Some((0, 1)));
        assert_eq!(normalize_selection_range(4, 4), None);
        assert_eq!(normalize_selection_range(-1, 5), None);
        assert_eq!(
            normalize_selection_range(0, MAX_SELECTION_CHARS),
            Some((0, MAX_SELECTION_CHARS))
        );
        assert_eq!(normalize_selection_range(0, MAX_SELECTION_CHARS + 1), None);
    }

    #[test]
    fn checks_editable_state_password_role_and_gtk_path() {
        assert!(is_editable_state(&[ATSPI_STATE_EDITABLE_BIT]));
        assert!(is_editable_state(&[
            ATSPI_STATE_EDITABLE_BIT | (1 << 11),
            0
        ]));
        assert!(!is_editable_state(&[1 << 11]));
        assert!(!is_editable_state(&[]));

        assert!(is_password_role(40));
        assert!(!is_password_role(60));

        assert!(is_gtk_a11y_path("/org/gnome/TextEditor/a11y/1"));
        assert!(!is_gtk_a11y_path("/org/a11y/atspi/accessible/1"));
        assert!(!is_gtk_a11y_path("/org/mozilla/firefox/accessible/1"));
    }

    #[test]
    fn sanitizes_char_extents_and_builds_corners() {
        assert_eq!(sanitize_char_rect(0, 0, 10, 18), None);
        assert_eq!(sanitize_char_rect(100, 200, -1, 18), None);
        assert_eq!(sanitize_char_rect(100, 200, 10, 0), None);
        assert_eq!(sanitize_char_rect(100, 200, 10, MAX_CHAR_HEIGHT_PX), None);

        let s = sanitize_char_rect(100, 200, 8, 20).unwrap();
        let e = sanitize_char_rect(250, 200, 0, 20).unwrap();
        assert_eq!(
            e,
            Rect {
                left: 250,
                top: 200,
                right: 251,
                bottom: 220
            }
        );
        assert_eq!(
            selection_corners(Some(s), Some(e)),
            Some((
                Point::new(100, 200),
                Point::new(100, 220),
                Point::new(251, 200),
                Point::new(251, 220),
            ))
        );
        assert_eq!(
            selection_corners(Some(s), None),
            Some((
                Point::new(100, 200),
                Point::new(100, 220),
                Point::new(108, 200),
                Point::new(108, 220),
            ))
        );
        assert_eq!(selection_corners(None, None), None);
    }

    #[test]
    fn state_handles_freshness_clearing_and_password_veto() {
        let t0 = Instant::now();
        let mut st = AtspiState::default();
        st.record_selection(AtspiSelection {
            text: "hello".into(),
            is_editable: true,
            start_rect: None,
            end_rect: None,
            seq: 5,
            updated_at: t0,
        });

        assert_eq!(
            st.latest_selection_if_fresh(
                Some(4),
                Duration::from_secs(2),
                t0 + Duration::from_millis(100)
            )
            .map(|s| s.text),
            Some("hello".into())
        );
        assert_eq!(
            st.latest_selection_if_fresh(
                Some(5),
                Duration::from_secs(2),
                t0 + Duration::from_millis(100)
            ),
            None
        );
        assert_eq!(
            st.latest_selection_if_fresh(None, Duration::from_secs(2), t0 + Duration::from_secs(3)),
            None
        );

        st.clear_selection();
        assert_eq!(
            st.latest_selection_if_fresh(None, Duration::from_secs(2), t0),
            None
        );

        st.record_password(t0 + Duration::from_millis(200));
        assert!(
            st.recent_password_event(t0 + Duration::from_millis(500), Duration::from_millis(600))
        );
        assert!(
            !st.recent_password_event(t0 + Duration::from_millis(900), Duration::from_millis(600))
        );
        assert_eq!(
            st.latest_selection_if_fresh(
                None,
                Duration::from_secs(2),
                t0 + Duration::from_millis(250)
            ),
            None
        );
    }

    #[test]
    fn pending_slot_coalesces_latest_wins() {
        let mut slot = PendingSlot::default();
        assert_eq!(slot.take(), None);
        slot.push(":1.10".into(), "/a/1".into(), 1);
        slot.push(":1.10".into(), "/a/2".into(), 2);
        assert_eq!(slot.take(), Some((":1.10".into(), "/a/2".into(), 2)));
        assert_eq!(slot.take(), None);
    }

    #[test]
    fn resolve_selection_corners_validates_and_scales_hidpi() {
        // Physical-pixel match accepted unchanged.
        let s = sanitize_char_rect(200, 520, 10, 22).unwrap();
        let e = sanitize_char_rect(340, 520, 10, 22).unwrap();
        assert_eq!(
            resolve_selection_corners(
                Some(s),
                Some(e),
                Point::new(205, 530),
                Point::new(345, 532),
                1.0,
                true,
            ),
            Some((
                Point::new(200, 520),
                Point::new(200, 542),
                Point::new(350, 520),
                Point::new(350, 542),
            ))
        );

        // HiDPI (scale = 2.0) logical AT-SPI2 rect automatically scaled to physical pixels.
        let s_dip = sanitize_char_rect(100, 260, 5, 11).unwrap();
        let e_dip = sanitize_char_rect(170, 260, 5, 11).unwrap();
        assert_eq!(
            resolve_selection_corners(
                Some(s_dip),
                Some(e_dip),
                Point::new(205, 530),
                Point::new(345, 532),
                2.0,
                true,
            ),
            Some((
                Point::new(200, 520),
                Point::new(200, 542),
                Point::new(350, 520),
                Point::new(350, 542),
            ))
        );

        // Window-relative / stale AT-SPI2 rect far above mouse drag rejected.
        let stale = sanitize_char_rect(200, 40, 120, 20).unwrap();
        assert_eq!(
            resolve_selection_corners(
                Some(stale),
                Some(stale),
                Point::new(205, 540),
                Point::new(320, 542),
                1.0,
                true,
            ),
            None
        );

        // Oversized container rect on single-line drag rejected.
        let tall_s = sanitize_char_rect(200, 400, 10, 20).unwrap();
        let tall_e = sanitize_char_rect(340, 620, 10, 20).unwrap();
        assert_eq!(
            resolve_selection_corners(
                Some(tall_s),
                Some(tall_e),
                Point::new(205, 540),
                Point::new(345, 542),
                1.0,
                true,
            ),
            None
        );

        // Multi-line drag matching start and end rects accepted.
        let ml_s = sanitize_char_rect(180, 420, 10, 20).unwrap();
        let ml_e = sanitize_char_rect(360, 560, 10, 20).unwrap();
        assert_eq!(
            resolve_selection_corners(
                Some(ml_s),
                Some(ml_e),
                Point::new(185, 430),
                Point::new(365, 570),
                1.0,
                true,
            ),
            Some((
                Point::new(180, 420),
                Point::new(180, 440),
                Point::new(370, 560),
                Point::new(370, 580),
            ))
        );

        // Non-mouse (hotkey) trigger accepts AT-SPI2 corners regardless of mouse position.
        assert_eq!(
            resolve_selection_corners(
                Some(stale),
                Some(stale),
                Point::new(205, 540),
                Point::new(320, 542),
                1.0,
                false,
            ),
            selection_corners(Some(stale), Some(stale))
        );
    }
}
