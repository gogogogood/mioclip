#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::thread::sleep;
use std::time::{Duration, Instant};

use mioclip_core::{
    CaptureMethod, Engine, Event, GestureDetector, MouseHook, RawMouseEvent, Selection,
};
use serde_json::Value;
use x11rb::connection::Connection;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConfigureWindowAux, ConnectionExt as _,
    InputFocus, MOTION_NOTIFY_EVENT, MapState, PropMode,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

const GTK4_FIXTURE: &str = r#"
import json, os, sys
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk, GLib

class TestWin(Gtk.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app)
        settings = Gtk.Settings.get_default()
        if settings is not None:
            settings.set_property("gtk-entry-select-on-focus", False)
        self.set_title("mioclip-atspi-e2e")
        self.set_decorated(False)
        self.set_default_size(640, 320)

        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=28)
        box.set_margin_top(28)
        box.set_margin_bottom(28)
        box.set_margin_start(28)
        box.set_margin_end(28)

        self.entry = Gtk.Entry()
        self.entry.set_width_chars(42)
        self.entry.set_text("Hello MioClip AT-SPI2 Editable")
        self.entry.set_position(0)
        self.entry.connect("notify::selection-bound", lambda w, _p: sys.stderr.write(f"  [gtk] entry sel={w.get_selection_bounds()}\n") and sys.stderr.flush())
        box.append(self.entry)

        self.label = Gtk.Label(label="ReadOnly Label Selection Text")
        self.label.set_selectable(True)
        self.label.set_halign(Gtk.Align.START)
        self.label.connect("notify::selection-bound", lambda w, _p: sys.stderr.write(f"  [gtk] label sel={w.get_selection_bounds()}\n") and sys.stderr.flush())
        box.append(self.label)

        self.password = Gtk.PasswordEntry()
        self.password.set_text("SuperSecretPassword123")
        box.append(self.password)

        self.set_child(box)
        self.present()
        GLib.timeout_add(350, self.emit_bounds)

    def rect_of(self, widget):
        ok, b = widget.compute_bounds(self)
        if not ok:
            return None
        return [round(b.get_x()), round(b.get_y()), round(b.get_width()), round(b.get_height())]

    def emit_bounds(self):
        self.set_focus(None)
        self.entry.select_region(0, 0)
        payload = {
            "pid": os.getpid(),
            "entry": self.rect_of(self.entry),
            "label": self.rect_of(self.label),
            "password": self.rect_of(self.password),
        }
        sys.stdout.write(json.dumps(payload) + "\n")
        sys.stdout.flush()
        return False

app = Gtk.Application(application_id="com.unifan.mioclip.atspi.e2e")
app.connect("activate", lambda a: TestWin(a))
app.run(None)
"#;

fn parse_rect(v: &Value, key: &str) -> (i32, i32, i32, i32) {
    let arr = v[key]
        .as_array()
        .unwrap_or_else(|| panic!("missing rect for {key}: {v}"));
    (
        arr[0].as_i64().unwrap() as i32,
        arr[1].as_i64().unwrap() as i32,
        arr[2].as_i64().unwrap() as i32,
        arr[3].as_i64().unwrap() as i32,
    )
}

fn find_window_by_pid(conn: &RustConnection, root: u32, target_pid: u32) -> Option<u32> {
    let wm_pid_atom = conn
        .intern_atom(false, b"_NET_WM_PID")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let tree = conn.query_tree(root).ok()?.reply().ok()?;
    for &win in tree.children.iter().rev() {
        let attrs = conn.get_window_attributes(win).ok()?.reply().ok()?;
        if attrs.map_state != MapState::VIEWABLE {
            continue;
        }
        if let Ok(cookie) = conn.get_property(false, win, wm_pid_atom, AtomEnum::CARDINAL, 0, 1)
            && let Ok(reply) = cookie.reply()
            && let Some(pid) = reply.value32().and_then(|mut it| it.next())
            && pid == target_pid
        {
            return Some(win);
        }
        let spec = ClientIdSpec {
            client: win,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        };
        if let Ok(cookie) = conn.res_query_client_ids(&[spec])
            && let Ok(reply) = cookie.reply()
            && reply
                .ids
                .iter()
                .any(|id| id.value.first().copied() == Some(target_pid))
        {
            return Some(win);
        }
    }
    None
}

fn xtest_drag(
    conn: &RustConnection,
    events: &Receiver<RawMouseEvent>,
    detector: &mut GestureDetector,
    engine: &Engine,
    start: (i32, i32),
    end: (i32, i32),
) -> Option<Selection> {
    // Drain stale events before starting this drag.
    while events.try_recv().is_ok() {}

    conn.xtest_fake_input(
        MOTION_NOTIFY_EVENT,
        0,
        0,
        0,
        start.0 as i16,
        start.1 as i16,
        0,
    )
    .expect("xtest move to start");
    conn.flush().expect("flush");
    sleep(Duration::from_millis(40));

    conn.xtest_fake_input(
        BUTTON_PRESS_EVENT,
        1,
        0,
        0,
        start.0 as i16,
        start.1 as i16,
        0,
    )
    .expect("xtest press");
    conn.flush().expect("flush");
    sleep(Duration::from_millis(50));

    let steps = 8;
    for i in 1..=steps {
        let x = start.0 + (end.0 - start.0) * i / steps;
        let y = start.1 + (end.1 - start.1) * i / steps;
        conn.xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, 0, x as i16, y as i16, 0)
            .expect("xtest drag move");
        conn.flush().expect("flush");
        sleep(Duration::from_millis(18));
    }

    conn.xtest_fake_input(BUTTON_RELEASE_EVENT, 1, 0, 0, end.0 as i16, end.1 as i16, 0)
        .expect("xtest release");
    conn.flush().expect("flush");

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match events.recv_timeout(Duration::from_millis(100)) {
            Ok(raw) => {
                if let Some(Event::Trigger(trigger)) = detector.on_event(raw) {
                    println!("  trigger={trigger:?}");
                    let sel = engine.capture(&trigger, false);
                    println!("  selection={sel:?}");
                    return sel;
                }
            }
            Err(_) => continue,
        }
    }
    panic!("timed out waiting for Trigger after drag {start:?} -> {end:?}");
}

#[test]
#[ignore = "live Linux Xvfb + AT-SPI2 + GTK4 E2E test"]
fn live_gtk4_atspi_selection_editability_geometry_and_password_guard() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("mioclip_core=debug"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_test_writer()
        .try_init();

    let (_hook, events) = MouseHook::start().expect("start MouseHook");
    let mut detector = GestureDetector::new(400);
    let mut engine = Engine::new();
    // Strictly verify zero-clipboard AT-SPI2 capture (no synthetic Ctrl+C).
    engine.set_clipboard_enabled(false);

    // Give AT-SPI2 monitor a moment to finish connecting.
    sleep(Duration::from_millis(600));

    let mut child = ChildGuard(
        Command::new("python3")
            .args(["-u", "-c", GTK4_FIXTURE])
            .env("GTK_A11Y", "atspi")
            .env("GDK_BACKEND", "x11")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn GTK4 fixture"),
    );

    let stdout = child.0.stdout.take().expect("fixture stdout");
    let mut line = String::new();
    BufReader::new(stdout)
        .read_line(&mut line)
        .expect("read fixture bounds JSON");
    println!("fixture bounds: {}", line.trim());
    let bounds: Value = serde_json::from_str(&line).expect("parse fixture JSON");
    let pid = bounds["pid"].as_u64().expect("pid") as u32;
    let entry = parse_rect(&bounds, "entry");
    let label = parse_rect(&bounds, "label");
    let password = parse_rect(&bounds, "password");

    let (conn, screen_num) = RustConnection::connect(None).expect("connect X11");
    let root = conn.setup().roots[screen_num].root;

    let find_deadline = Instant::now() + Duration::from_secs(5);
    let win = loop {
        if let Some(w) = find_window_by_pid(&conn, root, pid) {
            break w;
        }
        assert!(
            Instant::now() < find_deadline,
            "could not find X11 window for pid {pid}"
        );
        sleep(Duration::from_millis(50));
    };

    conn.configure_window(win, &ConfigureWindowAux::new().x(80).y(80))
        .expect("position fixture window");
    let net_active = conn
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    conn.change_property32(
        PropMode::REPLACE,
        root,
        net_active,
        AtomEnum::WINDOW,
        &[win],
    )
    .expect("set _NET_ACTIVE_WINDOW");
    conn.set_input_focus(InputFocus::PARENT, win, x11rb::CURRENT_TIME)
        .expect("set input focus");
    conn.flush().expect("flush");
    sleep(Duration::from_millis(500));

    let origin = conn
        .translate_coordinates(win, root, 0, 0)
        .expect("translate_coordinates")
        .reply()
        .expect("translate_coordinates reply");
    let ox = i32::from(origin.dst_x);
    let oy = i32::from(origin.dst_y);
    println!("window xid={win:#x} origin=({ox}, {oy})");

    // Case 1: Editable Gtk.Entry
    println!("=== Case 1: Gtk.Entry (editable) ===");
    let e_start = (ox + entry.0 + 10, oy + entry.1 + entry.3 / 2);
    let e_end = (
        ox + entry.0 + 210.min(entry.2 - 10),
        oy + entry.1 + entry.3 / 2,
    );
    let sel_entry = xtest_drag(&conn, &events, &mut detector, &engine, e_start, e_end)
        .expect("Case 1 (Gtk.Entry) should capture selection");
    assert_eq!(
        sel_entry.method,
        CaptureMethod::UiAutomation,
        "Case 1 should come from AT-SPI2 (UiAutomation), got {:?}",
        sel_entry.method
    );
    assert!(
        sel_entry.text.trim().chars().count() >= 20
            && "Hello MioClip AT-SPI2 Editable".contains(sel_entry.text.trim()),
        "Case 1 unexpected or truncated text ({} chars): {:?}",
        sel_entry.text.trim().chars().count(),
        sel_entry.text
    );
    assert!(sel_entry.is_editable, "Case 1 Gtk.Entry must be editable");
    println!(
        "  Case 1 OK: text={:?} is_editable={} pos_level={:?} start_top={:?} end_bottom={:?}",
        sel_entry.text,
        sel_entry.is_editable,
        sel_entry.pos_level,
        sel_entry.start_top,
        sel_entry.end_bottom
    );

    // Clear selection delay before Case 2.
    sleep(Duration::from_millis(250));

    // Case 2: Read-only selectable Gtk.Label
    println!("=== Case 2: Gtk.Label (read-only selectable) ===");
    let l_start = (ox + label.0 + 6, oy + label.1 + label.3 / 2);
    let l_end = (
        ox + label.0 + 180.min(label.2 - 6),
        oy + label.1 + label.3 / 2,
    );
    let sel_label = xtest_drag(&conn, &events, &mut detector, &engine, l_start, l_end)
        .expect("Case 2 (Gtk.Label) should capture selection");
    assert_eq!(
        sel_label.method,
        CaptureMethod::UiAutomation,
        "Case 2 should come from AT-SPI2 (UiAutomation), got {:?}",
        sel_label.method
    );
    assert!(
        sel_label.text.trim().chars().count() >= 18
            && "ReadOnly Label Selection Text".contains(sel_label.text.trim()),
        "Case 2 unexpected or truncated text ({} chars): {:?}",
        sel_label.text.trim().chars().count(),
        sel_label.text
    );
    assert!(
        !sel_label.is_editable,
        "Case 2 Gtk.Label must be read-only (is_editable=false)"
    );
    println!(
        "  Case 2 OK: text={:?} is_editable={} pos_level={:?} start_top={:?} end_bottom={:?}",
        sel_label.text,
        sel_label.is_editable,
        sel_label.pos_level,
        sel_label.start_top,
        sel_label.end_bottom
    );

    // Clear selection delay before Case 3.
    sleep(Duration::from_millis(250));

    // Case 3: Gtk.PasswordEntry (must be blocked by AT-SPI2 password guard)
    println!("=== Case 3: Gtk.PasswordEntry (password guard) ===");
    let p_start = (ox + password.0 + 10, oy + password.1 + password.3 / 2);
    let p_end = (
        ox + password.0 + 180.min(password.2 - 10),
        oy + password.1 + password.3 / 2,
    );
    let sel_pw = xtest_drag(&conn, &events, &mut detector, &engine, p_start, p_end);
    assert!(
        sel_pw.is_none(),
        "Case 3 (Gtk.PasswordEntry) must be blocked by password guard, got {sel_pw:?}"
    );
    println!("  Case 3 OK: blocked password entry cleanly");
}
