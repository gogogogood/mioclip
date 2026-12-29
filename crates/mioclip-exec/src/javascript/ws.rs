//! Lightweight synchronous-socket WebSocket (`ws://` / `wss://`) client pool for QuickJS.
//!
//! Reuses `tungstenite` + `rustls` + `rustls-platform-verifier` already linked by the host app
//! so extensions can talk to streaming endpoints (e.g., Edge TTS, voice/AI WS APIs) with zero
//! Tokio dependency and automatic connection cleanup when the JS invocation finishes.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use tungstenite::client::IntoClientRequest;
use tungstenite::http::header::{HeaderName, HeaderValue};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Connector, Message, WebSocket};

pub(super) const MAX_WS_CONNECTIONS: usize = 8;
pub(super) const MAX_WS_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
pub(super) const DEFAULT_WS_CONNECT_TIMEOUT_MS: u64 = 15_000;
pub(super) const DEFAULT_WS_RECV_TIMEOUT_MS: u64 = 30_000;
const MIN_WS_CONNECT_TIMEOUT_MS: u64 = 500;
const MAX_WS_TIMEOUT_MS: u64 = 60_000;
const MIN_WS_RECV_TIMEOUT_MS: u64 = 100;
const WS_POLL_SLICE: Duration = Duration::from_millis(80);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

type WsStream = WebSocket<MaybeTlsStream<TcpStream>>;
type WsSlot = Arc<Mutex<Option<WsStream>>>;

pub(super) struct WsRegistry {
    conns: Mutex<HashMap<u64, WsSlot>>,
    next_id: AtomicU64,
}

impl WsRegistry {
    pub(super) fn new() -> Self {
        Self {
            conns: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        }
    }

    pub(super) fn close_all(&self) {
        let drained: Vec<WsSlot> = {
            let mut guard = self.conns.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain().map(|(_, slot)| slot).collect()
        };
        for slot in drained {
            if let Some(mut ws) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = ws.close(None);
                drop(ws);
            }
        }
    }

    fn get_slot(&self, conn_id: u64) -> Option<WsSlot> {
        let guard = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(&conn_id).cloned()
    }

    fn remove_slot(&self, conn_id: u64) -> Option<WsSlot> {
        let mut guard = self.conns.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&conn_id)
    }
}

impl Drop for WsRegistry {
    fn drop(&mut self) {
        self.close_all();
    }
}

fn shared_ws_tls_config() -> Result<Arc<rustls::ClientConfig>, String> {
    use rustls_platform_verifier::BuilderVerifierExt as _;
    static TLS: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    TLS.get_or_init(|| {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("TLS protocol config failed: {e}"))?
            .with_platform_verifier()
            .map_err(|e| format!("TLS platform verifier init failed: {e}"))?
            .with_no_client_auth();
        Ok(Arc::new(cfg))
    })
    .clone()
}

pub(super) fn parse_ws_connect_opts(opts_json: &str) -> (Vec<(String, String)>, u64) {
    let mut headers = Vec::new();
    let mut timeout_ms = DEFAULT_WS_CONNECT_TIMEOUT_MS;
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(opts_json) {
        if let Some(t) = val.get("timeout").and_then(|v| v.as_u64()) {
            timeout_ms = t.clamp(MIN_WS_CONNECT_TIMEOUT_MS, MAX_WS_TIMEOUT_MS);
        }
        if let Some(h_obj) = val.get("headers").and_then(|v| v.as_object()) {
            for (k, v) in h_obj {
                if let Some(v_str) = v.as_str() {
                    headers.push((k.clone(), v_str.to_owned()));
                }
            }
        }
    }
    (headers, timeout_ms)
}

fn is_cancelled(cancel_flags: &[Arc<AtomicBool>]) -> bool {
    crate::is_cancelled() || cancel_flags.iter().any(|f| f.load(Ordering::Acquire))
}

fn set_stream_timeouts(ws: &WsStream, read: Option<Duration>, write: Option<Duration>) {
    let tcp = match ws.get_ref() {
        MaybeTlsStream::Plain(s) => Some(s),
        MaybeTlsStream::Rustls(s) => Some(s.get_ref()),
        _ => None,
    };
    if let Some(s) = tcp {
        let _ = s.set_read_timeout(read);
        let _ = s.set_write_timeout(write);
    }
}

pub(super) fn ws_connect(
    registry: &Arc<WsRegistry>,
    url: &str,
    headers: &[(String, String)],
    timeout_ms: u64,
    cancel_flags: &[Arc<AtomicBool>],
) -> Result<u64, String> {
    if is_cancelled(cancel_flags) {
        return Err("WebSocket connect cancelled".into());
    }
    let trimmed = url.trim();
    let low = trimmed.to_ascii_lowercase();
    let is_tls = if low.starts_with("wss://") {
        true
    } else if low.starts_with("ws://") {
        false
    } else {
        return Err("WebSocket URL must start with ws:// or wss://".into());
    };

    {
        let guard = registry.conns.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= MAX_WS_CONNECTIONS {
            return Err(format!(
                "Too many open WebSocket connections (limit: {MAX_WS_CONNECTIONS})"
            ));
        }
    }

    let mut req = trimmed
        .into_client_request()
        .map_err(|e| format!("Invalid WebSocket URL: {e}"))?;
    let host = req
        .uri()
        .host()
        .ok_or_else(|| "WebSocket URL missing host".to_owned())?
        .to_owned();
    let port = req
        .uri()
        .port_u16()
        .unwrap_or(if is_tls { 443 } else { 80 });

    if host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost") {
        super::process::allow_foreground_process();
    }

    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|e| format!("Invalid WebSocket header name '{k}': {e}"))?;
        let val = HeaderValue::from_str(v)
            .map_err(|e| format!("Invalid WebSocket header value for '{k}': {e}"))?;
        req.headers_mut().insert(name, val);
    }

    let timeout =
        Duration::from_millis(timeout_ms.clamp(MIN_WS_CONNECT_TIMEOUT_MS, MAX_WS_TIMEOUT_MS));
    let deadline = Instant::now() + timeout;

    let addrs: Vec<_> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| format!("WebSocket DNS resolve failed for {host}:{port}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("No addresses resolved for {host}:{port}"));
    }

    let mut tcp_opt = None;
    let mut last_err = String::new();
    for addr in addrs {
        if is_cancelled(cancel_flags) {
            return Err("WebSocket connect cancelled".into());
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            last_err = format!("connection timed out after {}ms", timeout.as_millis());
            break;
        }
        match TcpStream::connect_timeout(&addr, rem) {
            Ok(stream) => {
                tcp_opt = Some(stream);
                break;
            }
            Err(e) => {
                last_err = e.to_string();
            }
        }
    }
    let tcp = tcp_opt.ok_or_else(|| format!("WebSocket connect failed: {last_err}"))?;
    let _ = tcp.set_nodelay(true);
    let rem = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_millis(100));
    let _ = tcp.set_read_timeout(Some(rem));
    let _ = tcp.set_write_timeout(Some(rem));

    let connector = if is_tls {
        Some(Connector::Rustls(shared_ws_tls_config()?))
    } else {
        Some(Connector::Plain)
    };
    let ws_cfg = WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_WS_MESSAGE_BYTES));

    let (ws, _resp) = tungstenite::client_tls_with_config(req, tcp, Some(ws_cfg), connector)
        .map_err(|e| format!("WebSocket handshake failed: {e}"))?;
    set_stream_timeouts(&ws, Some(WS_POLL_SLICE), Some(WS_WRITE_TIMEOUT));

    let conn_id = registry.next_id.fetch_add(1, Ordering::Relaxed);
    {
        let mut guard = registry.conns.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= MAX_WS_CONNECTIONS {
            drop(guard);
            let mut ws = ws;
            let _ = ws.close(None);
            return Err(format!(
                "Too many open WebSocket connections (limit: {MAX_WS_CONNECTIONS})"
            ));
        }
        guard.insert(conn_id, Arc::new(Mutex::new(Some(ws))));
    }
    Ok(conn_id)
}

pub(super) fn ws_send(
    registry: &Arc<WsRegistry>,
    conn_id: u64,
    is_binary_b64: bool,
    data: &str,
) -> Result<(), String> {
    let slot = registry
        .get_slot(conn_id)
        .ok_or_else(|| "WebSocket connection is closed".to_owned())?;
    let msg = if is_binary_b64 {
        let compact: String = data.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(compact.as_bytes())
            .map_err(|e| format!("Invalid base64 payload: {e}"))?;
        if bytes.len() > MAX_WS_MESSAGE_BYTES {
            return Err(format!(
                "WebSocket message exceeds {MAX_WS_MESSAGE_BYTES} bytes limit"
            ));
        }
        Message::Binary(bytes.into())
    } else {
        if data.len() > MAX_WS_MESSAGE_BYTES {
            return Err(format!(
                "WebSocket message exceeds {MAX_WS_MESSAGE_BYTES} bytes limit"
            ));
        }
        Message::Text(data.to_owned().into())
    };
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    let ws = guard
        .as_mut()
        .ok_or_else(|| "WebSocket connection is closed".to_owned())?;
    ws.send(msg)
        .map_err(|e| format!("WebSocket send failed: {e}"))
}

pub(super) fn ws_recv(
    registry: &Arc<WsRegistry>,
    conn_id: u64,
    timeout_ms: u64,
    cancel_flags: &[Arc<AtomicBool>],
) -> Result<serde_json::Value, String> {
    let slot = registry
        .get_slot(conn_id)
        .ok_or_else(|| "WebSocket connection is closed".to_owned())?;
    let clamped_ms = timeout_ms.clamp(MIN_WS_RECV_TIMEOUT_MS, MAX_WS_TIMEOUT_MS);
    let timeout = Duration::from_millis(clamped_ms);
    let deadline = Instant::now() + timeout;

    loop {
        if is_cancelled(cancel_flags) {
            return Err("WebSocket recv cancelled".into());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "WebSocket recv timed out after {}ms",
                timeout.as_millis()
            ));
        }
        let read_res = {
            let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
            let Some(ws) = guard.as_mut() else {
                return Ok(serde_json::json!({
                    "type": "close",
                    "code": 1000,
                    "data": ""
                }));
            };
            match ws.read() {
                Ok(Message::Ping(p)) => {
                    let _ = ws.send(Message::Pong(p));
                    None
                }
                Ok(Message::Pong(_)) | Ok(Message::Frame(_)) => None,
                Ok(Message::Text(t)) => Some(Ok(serde_json::json!({
                    "type": "text",
                    "data": t.as_str()
                }))),
                Ok(Message::Binary(b)) => Some(Ok(serde_json::json!({
                    "type": "binary",
                    "data": base64::engine::general_purpose::STANDARD.encode(&b)
                }))),
                Ok(Message::Close(frame)) => {
                    let (code, reason) = match frame {
                        Some(f) => (u16::from(f.code), f.reason.to_string()),
                        None => (1000u16, String::new()),
                    };
                    let _ = guard.take();
                    Some(Ok(serde_json::json!({
                        "type": "close",
                        "code": code,
                        "data": reason
                    })))
                }
                Err(tungstenite::Error::Io(ref e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    None
                }
                Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                    let _ = guard.take();
                    Some(Ok(serde_json::json!({
                        "type": "close",
                        "code": 1000,
                        "data": ""
                    })))
                }
                Err(e) => Some(Err(format!("WebSocket recv failed: {e}"))),
            }
        };
        if let Some(res) = read_res {
            if let Ok(ref v) = res
                && v.get("type").and_then(|t| t.as_str()) == Some("close")
            {
                let _ = registry.remove_slot(conn_id);
            }
            return res;
        }
    }
}

pub(super) fn ws_close(registry: &Arc<WsRegistry>, conn_id: u64) -> Result<(), String> {
    if let Some(slot) = registry.remove_slot(conn_id)
        && let Some(mut ws) = slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    {
        let _ = ws.close(None);
        drop(ws);
    }
    Ok(())
}
