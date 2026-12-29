//! OS, clipboard, paste, open URL/path, key press, and subprocess bindings.

#[cfg(target_os = "macos")]
use std::path::Path;
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use rquickjs::{Ctx, Function, Object};

use crate::{ExecError, Invocation, send};

#[cfg(windows)]
use super::process::parse_show_window;
#[cfg(target_os = "macos")]
use super::process::resolve_macos_spawn_command;
use super::process::{allow_foreground_process, parse_cwd, parse_stdin};

pub(super) fn register_os_and_process_bindings<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    inv: &Invocation<'_>,
    deadline_ms: &Arc<AtomicU64>,
    started: Instant,
) -> Result<(), ExecError> {
    let deadline_ms = Arc::clone(deadline_ms);
    let _ = &deadline_ms;
    let _ = started;

    // 1. Native open URL
    let open_url_fn = Function::new(ctx.clone(), |url: String| -> bool {
        crate::open::url(&url).is_ok()
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_open_url", open_url_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    // 1b. Native open local path (optional reveal in default file manager, non-blocking)
    let open_path_fn = Function::new(ctx.clone(), |path: String, reveal: bool| -> bool {
        if reveal {
            crate::open::reveal_in_default_manager(&path)
        } else {
            crate::open::path_in_default_app(&path)
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_open_path", open_path_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    // 2. Native key press
    let press_key_fn = Function::new(ctx.clone(), |combo_str: String| -> bool {
        match mioclip_ext::keycombo::parse_step(&combo_str) {
            Ok((step, _warnings)) => {
                let unresolved = send::play(&[step]);
                unresolved == 0
            }
            Err(_) => false,
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_press_key", press_key_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    // 4. Native clipboard write & read (guarded against self-echo monitor events)
    let clip_write_fn = Function::new(ctx.clone(), |text: String| -> bool {
        let _internal = mioclip_core::clipboard_monitor::begin_internal_write();
        mioclip_core::capture::clipboard::write_text(&text)
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_clip_write", clip_write_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let clip_write_image_fn = Function::new(ctx.clone(), |raw_path: String| -> bool {
        let Ok(path) = crate::fs_ops::resolve_path(&raw_path) else {
            return false;
        };
        if crate::fs_ops::guard_not_protected_secret_path(&path).is_err() {
            return false;
        }
        crate::host_bridge::current_host_action_bridge()
            .is_some_and(|bridge| bridge.write_clipboard_image(&path))
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_clip_write_image", clip_write_image_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let clip_read_image_fn = Function::new(ctx.clone(), || -> String {
        let Some(bridge) = crate::host_bridge::current_host_action_bridge() else {
            return "null".to_owned();
        };
        let dest_dir = if let Some((root, ext_id)) = crate::current_cache_dir_target() {
            crate::storage::extension_cache_dir(&root, &ext_id).join("clipboard")
        } else {
            std::env::temp_dir().join("mioclip-clip-cache")
        };
        match bridge.read_clipboard_image(&dest_dir) {
            Some(info) => serde_json::to_string(&info).unwrap_or_else(|_| "null".to_owned()),
            None => "null".to_owned(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_clip_read_image", clip_read_image_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let notify_fn = Function::new(ctx.clone(), |raw_title: String, raw_body: String| -> bool {
        let title: String = raw_title
            .chars()
            .filter(|c| !c.is_control())
            .collect::<String>()
            .trim()
            .chars()
            .take(128)
            .collect();
        let body: String = raw_body
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect::<String>()
            .trim()
            .chars()
            .take(512)
            .collect();
        if title.is_empty() && body.is_empty() {
            return false;
        }
        let final_title = if title.is_empty() {
            "MioClip"
        } else {
            title.as_str()
        };
        crate::host_bridge::current_host_action_bridge()
            .is_some_and(|bridge| bridge.show_notification(final_title, &body))
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_notify", notify_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let clip_read_fn = Function::new(ctx.clone(), || -> String {
        mioclip_core::capture::clipboard::read_text().unwrap_or_default()
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_clip_read", clip_read_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let clip_read_files_fn = Function::new(ctx.clone(), || -> String {
        let Some(paths) = mioclip_core::capture::clipboard::read_file_drop() else {
            return "[]".to_owned();
        };
        let safe: Vec<String> = paths
            .into_iter()
            .filter(|raw| {
                crate::fs_ops::resolve_path(raw)
                    .ok()
                    .is_some_and(|p| crate::fs_ops::guard_not_protected_secret_path(&p).is_ok())
            })
            .collect();
        serde_json::to_string(&safe).unwrap_or_else(|_| "[]".to_owned())
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_clip_read_files", clip_read_files_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let clip_write_files_fn = Function::new(ctx.clone(), |paths_json: String| -> bool {
        let Ok(raw_paths) = serde_json::from_str::<Vec<String>>(&paths_json) else {
            return false;
        };
        let mut resolved = Vec::new();
        for raw in raw_paths.into_iter().take(256) {
            let Ok(p) = crate::fs_ops::resolve_path(&raw) else {
                continue;
            };
            if crate::fs_ops::guard_not_protected_secret_path(&p).is_err() {
                continue;
            }
            if p.exists() {
                resolved.push(p);
            }
        }
        if resolved.is_empty() {
            return false;
        }
        let refs: Vec<&std::path::Path> = resolved.iter().map(|p| p.as_path()).collect();
        let _internal = mioclip_core::clipboard_monitor::begin_internal_write();
        mioclip_core::capture::clipboard::write_file_drop(&refs)
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_clip_write_files", clip_write_files_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let ext_list_fn = Function::new(ctx.clone(), |provides_filter: String| -> String {
        let Some(bridge) = crate::host_bridge::current_host_action_bridge() else {
            return "[]".to_owned();
        };
        let filter = provides_filter.trim();
        let list = if filter.is_empty() {
            bridge.list_extensions()
        } else {
            bridge
                .list_extensions()
                .into_iter()
                .filter(|ext| ext.provides.iter().any(|p| p.eq_ignore_ascii_case(filter)))
                .collect()
        };
        serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_owned())
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_extensions_list", ext_list_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let ext_invoke_fn = Function::new(ctx.clone(), |ext_id: String, opts_json: String| -> String {
        if crate::host_bridge::current_invoke_depth()
            >= crate::host_bridge::MAX_EXTENSION_INVOKE_DEPTH
        {
            return serde_json::json!({
                "ok": false,
                "reason": "depth_limit",
                "error": "maximum cross-extension invoke depth exceeded"
            })
            .to_string();
        }
        let Some(bridge) = crate::host_bridge::current_host_action_bridge() else {
            return serde_json::json!({
                "ok": false,
                "reason": "unsupported"
            })
            .to_string();
        };
        let parsed = serde_json::from_str::<serde_json::Value>(&opts_json).unwrap_or_default();
        let req = crate::host_bridge::InvokeExtensionRequest {
            extension_id: ext_id,
            caller_extension_id: crate::current_extension_id(),
            service: parsed
                .get("service")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
            payload: parsed.get("payload").cloned(),
            text: parsed
                .get("text")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
            command_id: parsed
                .get("commandId")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
            action_id: parsed
                .get("actionId")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
            timeout_ms: None,
            target_hwnd: crate::host_bridge::current_target_hwnd(),
        };
        let res = bridge.invoke_extension(req);
        serde_json::to_string(&res).unwrap_or_else(|_| r#"{"ok":false}"#.to_owned())
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_extensions_invoke", ext_invoke_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let resolve_mirror_fn = Function::new(ctx.clone(), |url: String| -> String {
        let candidates = crate::host_bridge::current_host_action_bridge()
            .map(|b| b.resolve_mirror_urls(&url))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| vec![url]);
        serde_json::to_string(&candidates).unwrap_or_else(|_| "[]".to_owned())
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_resolve_mirror_urls", resolve_mirror_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    // 5. Native paste honoring rule-configured paste shortcut and optional target window focus restore
    let paste_shortcut = inv.paste_shortcut;
    let paste_fn = Function::new(ctx.clone(), move |text: String| -> bool {
        if !text.is_empty() {
            let _internal = mioclip_core::clipboard_monitor::begin_internal_write();
            mioclip_core::capture::clipboard::write_text(&text);
        }
        let target_hwnd = crate::host_bridge::current_target_hwnd();
        if target_hwnd != 0
            && let Some(bridge) = crate::host_bridge::current_host_action_bridge()
        {
            return bridge.focus_and_paste(target_hwnd, paste_shortcut);
        }
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        if target_hwnd == 0
            && mioclip_core::win::foreground_window()
                .is_some_and(mioclip_core::win::is_current_process_window)
        {
            return false;
        }
        let chord = crate::steps::paste_chord(paste_shortcut);
        let unresolved = send::play(&[chord]);
        unresolved == 0
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_paste", paste_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    // 5b. Generic hand-off to the MioClip selection action bar
    let trigger_actions_fn = Function::new(ctx.clone(), |text: String| -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let target_hwnd = crate::host_bridge::current_target_hwnd();
        crate::host_bridge::current_host_action_bridge()
            .is_some_and(|bridge| bridge.trigger_actions(text, target_hwnd))
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_trigger_actions", trigger_actions_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    // 6. Native run: executes command with concurrent pipe reading to prevent buffer deadlock
    let run_deadline = Arc::clone(&deadline_ms);
    let run_fn = Function::new(
            ctx.clone(),
            move |cmd: String, args_json: String, opts_json: String| -> String {
                if started.elapsed().as_millis() as u64 >= run_deadline.load(Ordering::Relaxed) {
                    return serde_json::json!({
                        "stdout": "",
                        "stderr": "Execution deadline exceeded before process could start",
                        "code": -1
                    })
                    .to_string();
                }

                #[cfg(windows)]
                let show_window = parse_show_window(&opts_json);
                let stdin_text = parse_stdin(&opts_json);
                let mut command = Command::new(&cmd);
                if let Some(cwd) = parse_cwd(&opts_json) {
                    command.current_dir(cwd);
                }
                command.stdin(if stdin_text.is_some() {
                    std::process::Stdio::piped()
                } else {
                    std::process::Stdio::null()
                });
                command.stdout(std::process::Stdio::piped());
                command.stderr(std::process::Stdio::piped());

                #[cfg(windows)]
                if !show_window {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    command.creation_flags(CREATE_NO_WINDOW);
                }
                #[cfg(not(windows))]
                crate::shell::apply_unix_path(&mut command);

                if let Ok(args_list) = serde_json::from_str::<Vec<String>>(&args_json) {
                    tracing::info!(cmd = %cmd, args_count = args_list.len(), "executing subprocess from JS");
                    tracing::trace!(cmd = %cmd, args = ?args_list, "subprocess arguments");
                    command.args(args_list);
                } else {
                    tracing::info!(cmd = %cmd, "executing subprocess from JS");
                }

                let mut child = match command.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::warn!(cmd = %cmd, error = %e, "failed to spawn subprocess from JS");
                        return serde_json::json!({
                            "stdout": "",
                            "stderr": e.to_string(),
                            "code": -1
                        })
                        .to_string();
                    }
                };

                let stdin_handle = stdin_text.and_then(|text| {
                    child.stdin.take().and_then(|mut stdin| {
                        std::thread::Builder::new()
                            .name("js-run-stdin".to_owned())
                            .spawn(move || {
                                use std::io::Write;
                                let _ = stdin.write_all(text.as_bytes());
                            })
                            .ok()
                    })
                });

                // Asynchronously drain stdout and stderr to avoid filling the OS pipe buffer.
                // Deliver over channels so a grandchild inheriting the pipe write-end after
                // the direct child exits can never hang the worker thread past deadline/cancel.
                const MAX_RUN_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;
                let (out_tx, out_rx) = std::sync::mpsc::channel::<Vec<u8>>();
                let has_stdout = child.stdout.take().and_then(|out| {
                    std::thread::Builder::new()
                        .name("js-run-stdout".to_owned())
                        .spawn(move || {
                            use std::io::Read;
                            let mut b = Vec::new();
                            let _ = out.take(MAX_RUN_OUTPUT_BYTES).read_to_end(&mut b);
                            let _ = out_tx.send(b);
                        })
                        .ok()
                });

                let (err_tx, err_rx) = std::sync::mpsc::channel::<Vec<u8>>();
                let has_stderr = child.stderr.take().and_then(|err| {
                    std::thread::Builder::new()
                        .name("js-run-stderr".to_owned())
                        .spawn(move || {
                            use std::io::Read;
                            let mut b = Vec::new();
                            let _ = err.take(MAX_RUN_OUTPUT_BYTES).read_to_end(&mut b);
                            let _ = err_tx.send(b);
                        })
                        .ok()
                });

                // Poll child process completion with 10ms ticks until deadline or cancel
                let status_res = loop {
                    if crate::is_cancelled() {
                        let _ = child.kill();
                        let _ = child.wait();
                        break Err("Command execution cancelled".to_string());
                    }
                    match child.try_wait() {
                        Ok(Some(status)) => break Ok(status),
                        Ok(None) => {
                            if started.elapsed().as_millis() as u64
                                >= run_deadline.load(Ordering::Relaxed)
                            {
                                let _ = child.kill();
                                let _ = child.wait();
                                break Err("Command execution timed out after exceeding 10s script limit".to_string());
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(e) => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break Err(e.to_string());
                        }
                    }
                };

                let drain_pipe = |rx: std::sync::mpsc::Receiver<Vec<u8>>, active: bool| -> Vec<u8> {
                    if !active {
                        return Vec::new();
                    }
                    let grace_end =
                        Instant::now() + Duration::from_millis(200);
                    loop {
                        if let Ok(bytes) = rx.try_recv() {
                            return bytes;
                        }
                        if crate::is_cancelled()
                            || Instant::now() >= grace_end
                            || started.elapsed().as_millis() as u64
                                >= run_deadline.load(Ordering::Relaxed)
                        {
                            return Vec::new();
                        }
                        match rx.recv_timeout(Duration::from_millis(15)) {
                            Ok(bytes) => return bytes,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                return Vec::new();
                            }
                        }
                    }
                };

                let (stdout_bytes, stderr_bytes) = if status_res.is_ok() {
                    let out = drain_pipe(out_rx, has_stdout.is_some());
                    let err = drain_pipe(err_rx, has_stderr.is_some());
                    (out, err)
                } else {
                    (Vec::new(), Vec::new())
                };
                drop(stdin_handle);

                match status_res {
                    Ok(status) => {
                        let code = status.code().unwrap_or(-1);
                        tracing::info!(cmd = %cmd, code = code, "subprocess finished");
                        serde_json::json!({
                            "stdout": String::from_utf8_lossy(&stdout_bytes).to_string(),
                            "stderr": String::from_utf8_lossy(&stderr_bytes).to_string(),
                            "code": code
                        })
                        .to_string()
                    }
                    Err(err_msg) => {
                        tracing::warn!(cmd = %cmd, error = %err_msg, "subprocess error");
                        serde_json::json!({
                            "stdout": "",
                            "stderr": err_msg,
                            "code": -1
                        })
                        .to_string()
                    }
                }
            },
        )
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_run", run_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    // 6b. Native spawn: launches detached GUI/CLI processes without blocking or stealing focus
    let spawn_fn = Function::new(
            ctx.clone(),
            move |cmd: String, args_json: String, opts_json: String| -> String {
                #[cfg(windows)]
                let show_window = parse_show_window(&opts_json);
                let stdin_text = parse_stdin(&opts_json);
                let args_list: Vec<String> =
                    serde_json::from_str::<Vec<String>>(&args_json).unwrap_or_default();
                #[cfg(target_os = "macos")]
                let (program, resolved_args) = {
                    let is_app_dir = Path::new(cmd.trim_end_matches('/')).is_dir();
                    resolve_macos_spawn_command(&cmd, &args_list, is_app_dir)
                };
                #[cfg(not(target_os = "macos"))]
                let (program, resolved_args) = (cmd.clone(), args_list);
                let mut command = Command::new(&program);
                if let Some(cwd) = parse_cwd(&opts_json) {
                    command.current_dir(cwd);
                }
                command.stdin(if stdin_text.is_some() {
                    std::process::Stdio::piped()
                } else {
                    std::process::Stdio::null()
                });
                command.stdout(std::process::Stdio::null());
                command.stderr(std::process::Stdio::null());

                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
                    command.creation_flags(if show_window {
                        CREATE_NEW_CONSOLE
                    } else {
                        CREATE_NO_WINDOW
                    });
                }
                #[cfg(not(windows))]
                crate::shell::apply_unix_path(&mut command);

            if !resolved_args.is_empty() {
                tracing::info!(cmd = %program, args_count = resolved_args.len(), "spawning detached process from JS");
                tracing::trace!(cmd = %program, args = ?resolved_args, "spawn arguments");
                command.args(&resolved_args);
            } else {
                tracing::info!(cmd = %program, "spawning detached process from JS");
            }

            allow_foreground_process();
            match command.spawn() {
                Ok(mut child) => {
                    let pid = child.id();
                    #[cfg(windows)]
                    {
                        if let (Some(text), Some(mut stdin)) = (stdin_text, child.stdin.take()) {
                            let _ = std::thread::Builder::new()
                                .name("js-spawn-stdin".to_owned())
                                .spawn(move || {
                                    use std::io::Write;
                                    let _ = stdin.write_all(text.as_bytes());
                                });
                        }
                    }
                    #[cfg(not(windows))]
                    {
                        let stdin_opt = child.stdin.take();
                        let _ = std::thread::Builder::new()
                            .name("reap-js-spawn".to_string())
                            .spawn(move || {
                                if let (Some(text), Some(mut stdin)) = (stdin_text, stdin_opt) {
                                    use std::io::Write;
                                    let _ = stdin.write_all(text.as_bytes());
                                }
                                let _ = child.wait();
                            });
                    }
                    serde_json::json!({
                        "ok": true,
                        "pid": pid,
                        "error": ""
                    })
                    .to_string()
                }
                Err(e) => {
                    tracing::warn!(cmd = %program, error = %e, "failed to spawn detached process from JS");
                    serde_json::json!({
                        "ok": false,
                        "pid": 0,
                        "error": e.to_string()
                    })
                    .to_string()
                }
            }
        })
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_spawn", spawn_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let audio_play_fn = Function::new(ctx.clone(), |target: String| -> String {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return serde_json::json!({ "ok": false, "error": "audio path or URL is empty" })
                .to_string();
        }
        let low = trimmed.to_ascii_lowercase();
        let res = if low.starts_with("http://") || low.starts_with("https://") {
            let url = trimmed.to_owned();
            super::http::run_cancellable_http(move || crate::speak::play_audio_url(&url))
        } else {
            crate::fs_ops::resolve_path(trimmed).and_then(|path| {
                crate::fs_ops::guard_not_protected_secret_path(&path)?;
                crate::speak::play_audio_file(&path)
            })
        };
        match res {
            Ok(()) => serde_json::json!({ "ok": true }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_audio_play", audio_play_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let audio_play_b64_fn = Function::new(ctx.clone(), |b64: String, format: String| -> String {
        let fmt = format.trim();
        match crate::speak::play_audio_base64(&b64, (!fmt.is_empty()).then_some(fmt)) {
            Ok(()) => serde_json::json!({ "ok": true }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_audio_play_base64", audio_play_b64_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let audio_speak_fn = Function::new(ctx.clone(), |text: String, lang: String| -> String {
        let l = lang.trim();
        match crate::speak::speak_text(&text, (!l.is_empty()).then_some(l)) {
            Ok(()) => serde_json::json!({ "ok": true }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_audio_speak", audio_speak_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let audio_stop_fn = Function::new(ctx.clone(), || -> bool {
        crate::speak::stop_speaking();
        true
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_audio_stop", audio_stop_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let audio_is_playing_fn =
        Function::new(ctx.clone(), || -> bool { crate::speak::is_speaking() })
            .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_audio_is_playing", audio_is_playing_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    Ok(())
}
