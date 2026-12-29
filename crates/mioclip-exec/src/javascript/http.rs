//! HTTP fetch, streaming SSE/chunk handling, UTF-8 draining, and async semaphore.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use super::process::allow_foreground_process;
use super::{
    DEFAULT_FETCH_TIMEOUT_MS, DEFAULT_STREAM_IDLE_TIMEOUT_MS, HTTP_CANCEL_POLL, MAX_FETCH_TIMEOUT,
    MAX_STREAM_IDLE_TIMEOUT, MAX_TOTAL_SCRIPT_TIMEOUT,
};

pub(super) const MAX_STREAM_BODY_BYTES: usize = 4 * 1024 * 1024;
pub(super) const MAX_UPLOAD_FILE_BYTES: usize = 20 * 1024 * 1024;
pub(super) const MAX_BINARY_FETCH_BYTES: usize = 16 * 1024 * 1024;

pub(super) const MAX_ASYNC_CONCURRENCY: usize = 8;

pub(super) struct AsyncSemaphore {
    active: std::sync::Mutex<usize>,
    cvar: std::sync::Condvar,
    limit: usize,
}

pub(super) struct AsyncSemaphorePermit<'a>(&'a AsyncSemaphore);

impl Drop for AsyncSemaphorePermit<'_> {
    fn drop(&mut self) {
        if let Ok(mut n) = self.0.active.lock() {
            *n = n.saturating_sub(1);
            self.0.cvar.notify_one();
        }
    }
}

impl AsyncSemaphore {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            active: std::sync::Mutex::new(0),
            cvar: std::sync::Condvar::new(),
            limit: limit.max(1),
        }
    }

    pub(super) fn acquire(
        &self,
        cancel_flags: &[Arc<AtomicBool>],
    ) -> Option<AsyncSemaphorePermit<'_>> {
        let mut active = self.active.lock().ok()?;
        loop {
            if cancel_flags.iter().any(|f| f.load(Ordering::Acquire)) {
                return None;
            }
            if *active < self.limit {
                *active += 1;
                return Some(AsyncSemaphorePermit(self));
            }
            let (guard, _) = self.cvar.wait_timeout(active, HTTP_CANCEL_POLL).ok()?;
            active = guard;
        }
    }
}

pub(super) enum AsyncTaskResult {
    Fetch(u64, serde_json::Value),
    Download(u64, serde_json::Value),
    DownloadProgress(u64, serde_json::Value),
    Dialog(u64, serde_json::Value),
    ScreenCapture(u64, serde_json::Value),
    Ocr(u64, serde_json::Value),
    ExtensionCall(u64, serde_json::Value),
    Ws(u64, serde_json::Value),
    Sleep(u64),
}

pub(super) struct MultipartField {
    pub(super) name: String,
    pub(super) value: Option<String>,
    pub(super) file_path: Option<String>,
    pub(super) filename: Option<String>,
    pub(super) content_type: Option<String>,
}

pub(super) struct ParsedFetchOpts {
    pub(super) method: String,
    pub(super) body: Option<String>,
    pub(super) body_file: Option<String>,
    pub(super) multipart: Option<Vec<MultipartField>>,
    pub(super) headers: Vec<(String, String)>,
    pub(super) timeout_ms: u64,
    pub(super) idle_timeout_ms: Option<u64>,
    pub(super) response_type: String,
    pub(super) secret_dir: Option<std::path::PathBuf>,
}

pub(super) fn parse_fetch_opts(opts_json: &str) -> ParsedFetchOpts {
    let mut method = "GET".to_string();
    let mut body = None;
    let mut body_file = None;
    let mut multipart = None;
    let mut headers = Vec::new();
    let mut timeout_ms = DEFAULT_FETCH_TIMEOUT_MS;
    let mut idle_timeout_ms = None;
    let mut response_type = String::new();
    let secret_dir = crate::current_secret_storage_target().map(|(d, _)| d);
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(opts_json) {
        if let Some(m) = val.get("method").and_then(|v| v.as_str()) {
            method = m.to_uppercase();
        }
        if let Some(b) = val.get("body").and_then(|v| v.as_str()) {
            body = Some(b.to_string());
        }
        if let Some(bf) = val
            .get("bodyFile")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        {
            body_file = Some(bf.to_string());
        }
        if let Some(arr) = val.get("multipart").and_then(|v| v.as_array()) {
            let mut fields = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let Some(name) = obj
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                else {
                    continue;
                };
                fields.push(MultipartField {
                    name: name.to_owned(),
                    value: obj.get("value").and_then(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .or_else(|| (!v.is_null()).then(|| v.to_string()))
                    }),
                    file_path: obj
                        .get("filePath")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned),
                    filename: obj
                        .get("filename")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned),
                    content_type: obj
                        .get("contentType")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned),
                });
            }
            if !fields.is_empty() {
                multipart = Some(fields);
            }
        }
        if let Some(t) = val.get("timeout").and_then(|v| v.as_u64()) {
            timeout_ms = t;
        }
        idle_timeout_ms = val
            .get("idleTimeout")
            .or_else(|| val.get("streamTimeout"))
            .and_then(|v| v.as_u64());
        if let Some(rt) = val.get("responseType").and_then(|v| v.as_str()) {
            response_type = rt.trim().to_ascii_lowercase();
        }
        if let Some(h_obj) = val.get("headers").and_then(|v| v.as_object()) {
            for (k, v) in h_obj {
                if let Some(v_str) = v.as_str() {
                    headers.push((k.clone(), v_str.to_string()));
                }
            }
        }
    }
    ParsedFetchOpts {
        method,
        body,
        body_file,
        multipart,
        headers,
        timeout_ms,
        idle_timeout_ms,
        response_type,
        secret_dir,
    }
}

fn sanitize_multipart_header_val(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c != '\r' && c != '\n' && c != '"')
        .collect()
}

fn read_upload_file(
    raw_path: &str,
    secret_dir: Option<&std::path::Path>,
) -> Result<(String, Vec<u8>), String> {
    let path = crate::fs_ops::resolve_path(raw_path)?;
    crate::fs_ops::guard_not_protected_secret_path_with(&path, secret_dir)?;
    let meta = std::fs::metadata(&path).map_err(|e| format!("failed to stat upload file: {e}"))?;
    if !meta.is_file() {
        return Err("upload path is not a regular file".into());
    }
    if meta.len() > MAX_UPLOAD_FILE_BYTES as u64 {
        return Err(format!(
            "upload file exceeds {MAX_UPLOAD_FILE_BYTES} bytes limit ({} bytes)",
            meta.len()
        ));
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("failed to read upload file: {e}"))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_owned();
    Ok((name, bytes))
}

fn encode_multipart(
    fields: &[MultipartField],
    secret_dir: Option<&std::path::Path>,
) -> Result<(String, Vec<u8>), String> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let boundary = format!("----MioClipBoundary{}{nanos}", std::process::id());
    let mut out: Vec<u8> = Vec::new();
    for field in fields {
        let name = sanitize_multipart_header_val(&field.name);
        if name.is_empty() {
            continue;
        }
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        if let Some(ref raw_path) = field.file_path {
            let (default_name, bytes) = read_upload_file(raw_path, secret_dir)?;
            if out.len().saturating_add(bytes.len()) > MAX_UPLOAD_FILE_BYTES {
                return Err(format!(
                    "multipart payload exceeds {MAX_UPLOAD_FILE_BYTES} bytes limit"
                ));
            }
            let filename =
                sanitize_multipart_header_val(field.filename.as_deref().unwrap_or(&default_name));
            let ct = sanitize_multipart_header_val(
                field
                    .content_type
                    .as_deref()
                    .unwrap_or("application/octet-stream"),
            );
            out.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {ct}\r\n\r\n"
                )
                .as_bytes(),
            );
            out.extend_from_slice(&bytes);
            out.extend_from_slice(b"\r\n");
        } else {
            let val = field.value.as_deref().unwrap_or("");
            if out.len().saturating_add(val.len()) > MAX_UPLOAD_FILE_BYTES {
                return Err(format!(
                    "multipart payload exceeds {MAX_UPLOAD_FILE_BYTES} bytes limit"
                ));
            }
            out.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
            );
            out.extend_from_slice(val.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
    }
    out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok((format!("multipart/form-data; boundary={boundary}"), out))
}

pub(super) fn build_http_request(
    url: &str,
    opts: &ParsedFetchOpts,
) -> Result<ureq::http::Request<Vec<u8>>, String> {
    let method = match opts.method.as_str() {
        "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" => opts.method.as_str(),
        _ => "GET",
    };
    let mut req = ureq::http::Request::builder().method(method).uri(url);
    let has_content_type = opts
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    for (k, v) in &opts.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let body_bytes = if let Some(ref fields) = opts.multipart {
        let (ct_header, bytes) = encode_multipart(fields, opts.secret_dir.as_deref())?;
        if !has_content_type {
            req = req.header("Content-Type", ct_header);
        }
        bytes
    } else if let Some(ref raw_path) = opts.body_file {
        let (_name, bytes) = read_upload_file(raw_path, opts.secret_dir.as_deref())?;
        bytes
    } else {
        opts.body.as_deref().unwrap_or("").as_bytes().to_vec()
    };
    req.body(body_bytes)
        .map_err(|e| ureq::Error::from(e).to_string())
}

pub(super) fn run_cancellable_http<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    if crate::is_cancelled() {
        return Err("Request cancelled".into());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    if let Err(e) = std::thread::Builder::new()
        .name("js-http-worker".to_owned())
        .spawn(move || {
            let _ = tx.send(f());
        })
    {
        return Err(format!("failed to spawn HTTP worker thread: {e}"));
    }
    loop {
        match rx.recv_timeout(HTTP_CANCEL_POLL) {
            Ok(res) => return res,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if crate::is_cancelled() {
                    return Err("Request cancelled".into());
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("HTTP worker terminated unexpectedly".into());
            }
        }
    }
}

pub(super) fn execute_single_fetch(
    url: &str,
    opts: &ParsedFetchOpts,
    effective_timeout: Duration,
) -> Result<(u16, String, bool, String), String> {
    let req = build_http_request(url, opts)?;
    let agent = crate::http::agent(effective_timeout, false);
    let mut resp = agent.run(req).map_err(|e| e.to_string())?;
    let status = resp.status();
    let status_u16 = status.as_u16();
    let status_text = status.canonical_reason().unwrap_or_default().to_string();
    let is_ok = status.is_success();
    let body = if opts.response_type == "base64" {
        use base64::Engine as _;
        use std::io::Read as _;
        let mut bytes = Vec::new();
        resp.body_mut()
            .as_reader()
            .take((MAX_BINARY_FETCH_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > MAX_BINARY_FETCH_BYTES {
            return Err(format!(
                "binary fetch response exceeds {MAX_BINARY_FETCH_BYTES} bytes limit"
            ));
        }
        base64::engine::general_purpose::STANDARD.encode(&bytes)
    } else {
        resp.body_mut()
            .read_to_string()
            .map_err(|e| e.to_string())?
    };
    Ok((status_u16, status_text, is_ok, body))
}

pub(super) fn run_http_request_body(
    url: &str,
    opts: ParsedFetchOpts,
    started: Instant,
    deadline_ms: &Arc<AtomicU64>,
) -> Result<(u16, String, bool, String), String> {
    let elapsed = started.elapsed();
    let total_remaining = MAX_TOTAL_SCRIPT_TIMEOUT
        .saturating_sub(elapsed)
        .max(Duration::from_millis(1));
    let effective_timeout = Duration::from_millis(
        opts.timeout_ms
            .clamp(1, MAX_FETCH_TIMEOUT.as_millis() as u64),
    )
    .min(total_remaining);
    let fetch_deadline_ms = (elapsed + effective_timeout + Duration::from_secs(5))
        .min(MAX_TOTAL_SCRIPT_TIMEOUT)
        .as_millis() as u64;
    deadline_ms.fetch_max(fetch_deadline_ms, Ordering::Relaxed);
    let log_url = url.split('?').next().unwrap_or(url);
    if log_url.starts_with("http://127.0.0.1") || log_url.starts_with("http://localhost") {
        allow_foreground_process();
    }
    tracing::info!(url = %log_url, method = %opts.method, timeout_ms = effective_timeout.as_millis(), "executing fetch from JS");

    let url_owned = url.to_owned();
    run_cancellable_http(move || execute_single_fetch(&url_owned, &opts, effective_timeout))
}

pub(super) fn run_http_stream_open(
    url: &str,
    opts: ParsedFetchOpts,
    started: Instant,
    deadline_ms: &Arc<AtomicU64>,
) -> Result<(ureq::http::Response<ureq::Body>, Duration), String> {
    let elapsed = started.elapsed();
    let total_remaining = MAX_TOTAL_SCRIPT_TIMEOUT
        .saturating_sub(elapsed)
        .max(Duration::from_millis(1));
    let response_timeout = Duration::from_millis(
        opts.timeout_ms
            .clamp(1, MAX_FETCH_TIMEOUT.as_millis() as u64),
    )
    .min(total_remaining);
    let idle_timeout = Duration::from_millis(
        opts.idle_timeout_ms
            .unwrap_or(DEFAULT_STREAM_IDLE_TIMEOUT_MS)
            .clamp(1, MAX_STREAM_IDLE_TIMEOUT.as_millis() as u64),
    );
    let fetch_deadline_ms = (elapsed + response_timeout + Duration::from_secs(5))
        .min(MAX_TOTAL_SCRIPT_TIMEOUT)
        .as_millis() as u64;
    deadline_ms.fetch_max(fetch_deadline_ms, Ordering::Relaxed);
    let log_url = url.split('?').next().unwrap_or(url);
    if log_url.starts_with("http://127.0.0.1") || log_url.starts_with("http://localhost") {
        allow_foreground_process();
    }
    tracing::info!(
        url = %log_url,
        method = %opts.method,
        response_timeout_ms = response_timeout.as_millis(),
        idle_timeout_ms = idle_timeout.as_millis(),
        "executing streaming fetch from JS"
    );

    let req = build_http_request(url, &opts)?;
    let resp = run_cancellable_http(move || {
        let agent = crate::http::stream_agent(response_timeout, total_remaining, false);
        agent.run(req).map_err(|e| e.to_string())
    })?;
    Ok((resp, idle_timeout))
}

pub(super) fn drain_valid_utf8(pending: &mut Vec<u8>, flush: bool) -> String {
    let mut out = String::new();
    while !pending.is_empty() {
        match std::str::from_utf8(pending) {
            Ok(valid) => {
                out.push_str(valid);
                pending.clear();
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0 {
                    out.push_str(std::str::from_utf8(&pending[..valid_len]).unwrap_or_default());
                    pending.drain(..valid_len);
                    continue;
                }
                if let Some(invalid_len) = err.error_len() {
                    out.push('\u{FFFD}');
                    pending.drain(..invalid_len);
                } else if flush {
                    out.push('\u{FFFD}');
                    pending.clear();
                } else {
                    break;
                }
            }
        }
    }
    out
}
