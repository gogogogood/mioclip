//! Single-thread stateful QuickJS event host for extensions declaring `events` in `Config.json`.
//!
//! Lifecycle:
//! - Only extensions that are enabled, declare an event in `events`, and hold any required
//!   entitlement receive events (and lazy-initialize a warm VM on first event).
//! - Module-level JS variables persist across `onEvent` calls inside that VM until the extension
//!   is disabled, removed, reloaded (fingerprint change), crashes/times out, or the host shuts down.
//! - Each VM is capped at 16 MiB RAM and bounded per-call interrupt deadlines (`onStart`: 2s,
//!   `onEvent`: 3s, `onStop`: 500ms).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::Instant;

use mioclip_core::manifest::{CopyShortcut, PasteShortcut};
use mioclip_ext::keycombo::Modifiers;
use mioclip_ext::model::ScriptSource;
use rquickjs::{Context, Runtime, Value};

use super::{
    bindings_os, bindings_storage, bindings_ui, build_context_json, build_input_json,
    build_modifiers_json, make_js_log_scope, polyfills,
};
use crate::{ExecError, Invocation};

const EVENT_VM_MEMORY_LIMIT: usize = 16 * 1024 * 1024;
const ON_START_TIMEOUT_MS: u64 = 2_000;
const ON_EVENT_TIMEOUT_MS: u64 = 3_000;
const ON_STOP_TIMEOUT_MS: u64 = 500;
const EVENT_CHANNEL_CAP: usize = 64;
const GC_EVERY_N_EVENTS: u32 = 16;

/// Maps sensitive event names to their required `Config.json` entitlement.
pub fn event_requires_entitlement(event_type: &str) -> Option<&'static str> {
    match event_type {
        "clipboard.change" => Some("clipboard"),
        _ => None,
    }
}

/// Checks whether `spec` is authorized and subscribed to `event_type`.
pub fn spec_subscribes_to(spec: &EventExtSpec, event_type: &str) -> bool {
    if !spec.events.iter().any(|e| e == event_type) {
        return false;
    }
    if let Some(req) = event_requires_entitlement(event_type) {
        return spec.entitlements.iter().any(|e| e == req);
    }
    true
}

#[derive(Debug, Clone)]
pub struct ExtensionEvent {
    pub event_type: String,
    pub payload: serde_json::Value,
    /// When `Some`, delivers only to this extension ID (for per-extension enriched payloads
    /// such as image files saved under the subscriber's own `dataDir`).
    pub target_extension_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EventExtSpec {
    pub extension_id: String,
    pub fingerprint: String,
    pub script_source: ScriptSource,
    pub base_dir: Option<PathBuf>,
    pub events: Vec<String>,
    pub entitlements: Vec<String>,
    pub options: HashMap<String, String>,
    pub boolean_options: HashSet<String>,
    pub number_options: HashSet<String>,
    pub storage_dir: Option<PathBuf>,
    pub sync_storage_dir: Option<PathBuf>,
    pub secret_storage_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
}

type SubscriptionCallback =
    Box<dyn Fn(&HashSet<String>, &HashMap<String, Vec<EventExtSpec>>) + Send + 'static>;

enum HostCommand {
    SyncExtensions(Vec<EventExtSpec>),
    Dispatch(ExtensionEvent),
    Gc,
    Flush(mpsc::SyncSender<()>),
    Shutdown,
}

struct LiveEventVm {
    // Keep `context` declared before `runtime` so Rust drops the Context first.
    context: Context,
    runtime: Runtime,
    created_at: Instant,
    deadline_ms: Arc<AtomicU64>,
    fingerprint: String,
    log_scope: String,
    started: bool,
    events_since_gc: u32,
}

impl LiveEventVm {
    fn run_gc(&self) {
        self.runtime.run_gc();
    }
    fn set_deadline(&self, timeout_ms: u64) {
        let now = self.created_at.elapsed().as_millis() as u64;
        self.deadline_ms
            .store(now.saturating_add(timeout_ms), Ordering::Relaxed);
    }

    fn clear_deadline(&self) {
        self.deadline_ms.store(0, Ordering::Relaxed);
    }

    fn pump_jobs(&self) -> Result<(), String> {
        loop {
            match self.runtime.execute_pending_job() {
                Ok(true) => continue,
                Ok(false) => return Ok(()),
                Err(e) => return Err(format!("pending job error: {e}")),
            }
        }
    }

    fn run_in_scope<R>(&self, spec: &EventExtSpec, f: impl FnOnce() -> R) -> R {
        crate::with_extension_scope_full(
            spec.storage_dir.clone(),
            spec.sync_storage_dir.clone(),
            spec.secret_storage_dir.clone(),
            spec.data_dir.clone(),
            spec.extension_id.clone(),
            f,
        )
    }

    fn create(spec: &EventExtSpec) -> Result<Self, ExecError> {
        let transformed =
            crate::module_rt::prepare_module_source(&spec.script_source, spec.base_dir.as_deref())?;
        let runtime = Runtime::new().map_err(|e| ExecError::JavaScript(e.to_string()))?;
        runtime.set_memory_limit(EVENT_VM_MEMORY_LIMIT);
        let created_at = Instant::now();
        let deadline_ms = Arc::new(AtomicU64::new(0));
        let int_deadline = Arc::clone(&deadline_ms);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let dl = int_deadline.load(Ordering::Relaxed);
            dl != 0 && created_at.elapsed().as_millis() as u64 > dl
        })));
        let context = Context::full(&runtime).map_err(|e| ExecError::JavaScript(e.to_string()))?;
        let log_scope = make_js_log_scope(Some(&spec.extension_id));
        let vm = Self {
            context,
            runtime,
            created_at,
            deadline_ms,
            fingerprint: spec.fingerprint.clone(),
            log_scope,
            started: false,
            events_since_gc: 0,
        };

        vm.set_deadline(ON_START_TIMEOUT_MS);
        let init_res = vm.run_in_scope(spec, || {
            let inv = Invocation {
                full_text: "",
                matched: "",
                html: None,
                markdown: None,
                options: &spec.options,
                boolean_options: Some(&spec.boolean_options),
                number_options: Some(&spec.number_options),
                item: None,
                modifiers: Modifiers::default(),
                can_paste: false,
                can_cut: false,
                app_name: "",
                process: "",
                copy_shortcut: CopyShortcut::default(),
                paste_shortcut: PasteShortcut::default(),
                paste_settle_ms: None,
            };
            let ui_rec = bindings_ui::UiOutcomeRecorders::new();
            vm.context.with(|ctx| -> Result<(), ExecError> {
                let globals = ctx.globals();
                bindings_os::register_os_and_process_bindings(
                    &ctx,
                    &globals,
                    &inv,
                    &vm.deadline_ms,
                    vm.created_at,
                )?;
                bindings_storage::register_fs_and_storage_bindings(
                    &ctx,
                    &globals,
                    &vm.deadline_ms,
                    vm.created_at,
                )?;
                bindings_ui::register_ui_and_log_bindings(
                    &ctx,
                    &globals,
                    &inv,
                    &ui_rec,
                    &vm.log_scope,
                )?;

                let options_obj = rquickjs::Object::new(ctx.clone())
                    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
                for (k, v) in &spec.options {
                    let is_bool_opt = spec.boolean_options.contains(k);
                    let is_num_opt = spec.number_options.contains(k);
                    if is_bool_opt && (v == "1" || v.eq_ignore_ascii_case("true")) {
                        options_obj
                            .set(k.as_str(), true)
                            .map_err(|e| ExecError::JavaScript(e.to_string()))?;
                    } else if is_bool_opt && (v == "0" || v.eq_ignore_ascii_case("false")) {
                        options_obj
                            .set(k.as_str(), false)
                            .map_err(|e| ExecError::JavaScript(e.to_string()))?;
                    } else if is_num_opt
                        && let Ok(num) = v.trim().parse::<f64>()
                        && num.is_finite()
                    {
                        options_obj
                            .set(k.as_str(), num)
                            .map_err(|e| ExecError::JavaScript(e.to_string()))?;
                    } else {
                        options_obj
                            .set(k.as_str(), v.as_str())
                            .map_err(|e| ExecError::JavaScript(e.to_string()))?;
                    }
                }
                globals
                    .set("__mioclip_options_obj", options_obj)
                    .map_err(|e| ExecError::JavaScript(e.to_string()))?;

                let input_json = serde_json::to_string(&build_input_json(&inv))
                    .unwrap_or_else(|_| "{}".into());
                let context_json =
                    serde_json::to_string(&build_context_json(&inv, spec.base_dir.as_deref()))
                        .unwrap_or_else(|_| "{}".into());
                let modifiers_json = serde_json::to_string(&build_modifiers_json(&inv))
                    .unwrap_or_else(|_| "{}".into());
                let identifier_json =
                    serde_json::to_string(&spec.extension_id).unwrap_or_else(|_| "\"\"".into());
                let bootstrap = polyfills::build_bootstrap_code(
                    &input_json,
                    &context_json,
                    &modifiers_json,
                    "null",
                    &identifier_json,
                    "\"\"",
                );

                ctx.eval::<(), _>(polyfills::WEB_POLYFILLS)
                    .map_err(|e| ExecError::JavaScript(format!("polyfill error: {e}")))?;
                ctx.eval::<(), _>(bootstrap)
                    .map_err(|e| ExecError::JavaScript(format!("bootstrap error: {e}")))?;

                let module_json =
                    serde_json::to_string(&transformed).unwrap_or_else(|_| "\"\"".into());
                let load_code = format!(
                    r#"
var __mioclip_ev_module = {{ exports: {{}} }};
(function(module, exports) {{
  globalThis.defineExtension = function(def) {{ module.exports = def; return def; }};
  eval({module_json});
}})(__mioclip_ev_module, __mioclip_ev_module.exports);
globalThis.__mioclip_event_def = (__mioclip_ev_module.exports && __mioclip_ev_module.exports.default)
  ? __mioclip_ev_module.exports.default
  : __mioclip_ev_module.exports;
"#
                );
                ctx.eval::<(), _>(load_code)
                    .map_err(|e| Self::format_ctx_error(&ctx, e))?;
                Ok(())
            })
        });
        if let Err(e) = init_res {
            vm.clear_deadline();
            return Err(e);
        }
        if let Err(e) = vm.run_in_scope(spec, || vm.pump_jobs()) {
            vm.clear_deadline();
            return Err(ExecError::JavaScript(e));
        }
        vm.clear_deadline();
        Ok(vm)
    }

    fn format_ctx_error(ctx: &rquickjs::Ctx<'_>, e: rquickjs::Error) -> ExecError {
        let detail = ctx
            .catch()
            .as_exception()
            .map(|exc| {
                let msg = exc.message().unwrap_or_default();
                let stack = exc.stack().unwrap_or_default();
                if stack.is_empty() {
                    msg
                } else {
                    format!("{msg}\n{stack}")
                }
            })
            .unwrap_or_else(|| e.to_string());
        ExecError::JavaScript(detail)
    }

    fn ensure_started(&mut self, spec: &EventExtSpec) -> Result<(), ExecError> {
        if self.started {
            return Ok(());
        }
        self.set_deadline(ON_START_TIMEOUT_MS);
        let res = self.run_in_scope(spec, || {
            let eval = self.context.with(|ctx| -> Result<(), ExecError> {
                let code = r#"
(function() {
  var d = globalThis.__mioclip_event_def;
  if (d && typeof d.onStart === "function") {
    return d.onStart(mioclip.options, mioclip.context);
  }
})();
"#;
                let _: Value = ctx
                    .eval(code)
                    .map_err(|e| Self::format_ctx_error(&ctx, e))?;
                Ok(())
            });
            eval?;
            self.pump_jobs().map_err(ExecError::JavaScript)
        });
        self.clear_deadline();
        self.started = true;
        res
    }

    fn dispatch(&mut self, spec: &EventExtSpec, ev: &ExtensionEvent) -> Result<(), ExecError> {
        self.ensure_started(spec)?;
        let mut obj = match &ev.payload {
            serde_json::Value::Object(map) => map.clone(),
            other => {
                let mut m = serde_json::Map::new();
                m.insert("data".to_owned(), other.clone());
                m
            }
        };
        obj.insert(
            "type".to_owned(),
            serde_json::Value::String(ev.event_type.clone()),
        );
        let ev_json =
            serde_json::to_string(&serde_json::Value::Object(obj)).unwrap_or_else(|_| "{}".into());

        self.set_deadline(ON_EVENT_TIMEOUT_MS);
        let res = self.run_in_scope(spec, || {
            let eval = self.context.with(|ctx| -> Result<(), ExecError> {
                let code = format!(
                    r#"
(function() {{
  var d = globalThis.__mioclip_event_def;
  if (d && typeof d.onEvent === "function") {{
    return d.onEvent({ev_json}, mioclip.options, mioclip.context);
  }}
}})();
"#
                );
                let _: Value = ctx
                    .eval(code)
                    .map_err(|e| Self::format_ctx_error(&ctx, e))?;
                Ok(())
            });
            eval?;
            self.pump_jobs().map_err(ExecError::JavaScript)
        });
        self.clear_deadline();
        res
    }

    fn call_stop(&self, spec: Option<&EventExtSpec>) {
        self.set_deadline(ON_STOP_TIMEOUT_MS);
        let run = || {
            let _ = self.context.with(|ctx| -> rquickjs::Result<()> {
                let code = r#"
(function() {
  var d = globalThis.__mioclip_event_def;
  if (d && typeof d.onStop === "function") {
    return d.onStop(mioclip.options, mioclip.context);
  }
})();
"#;
                let _: Value = ctx.eval(code)?;
                Ok(())
            });
            let _ = self.pump_jobs();
        };
        if let Some(s) = spec {
            self.run_in_scope(s, run);
        } else {
            run();
        }
        self.clear_deadline();
    }
}

pub struct ExtensionEventHost {
    tx: Mutex<Option<mpsc::SyncSender<HostCommand>>>,
    shutdown_flag: Arc<AtomicBool>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl ExtensionEventHost {
    pub fn spawn(on_subscriptions_changed: SubscriptionCallback) -> Self {
        let (tx, rx) = mpsc::sync_channel::<HostCommand>(EVENT_CHANNEL_CAP);
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&shutdown_flag);
        let spawned = std::thread::Builder::new()
            .name("mioclip-ext-events".into())
            .spawn(move || {
                let mut specs: HashMap<String, EventExtSpec> = HashMap::new();
                let mut vms: HashMap<String, LiveEventVm> = HashMap::new();

                while !stop_bg.load(Ordering::Acquire) {
                    let Ok(cmd) = rx.recv() else {
                        break;
                    };
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    match cmd {
                        HostCommand::SyncExtensions(next_list) => {
                            let next_map: HashMap<String, EventExtSpec> = next_list
                                .into_iter()
                                .map(|s| (s.extension_id.clone(), s))
                                .collect();
                            let stale_ids: Vec<String> = vms
                                .iter()
                                .filter_map(|(id, vm)| match next_map.get(id) {
                                    Some(spec) if spec.fingerprint == vm.fingerprint => None,
                                    _ => Some(id.clone()),
                                })
                                .collect();
                            for id in stale_ids {
                                if let Some(vm) = vms.remove(&id) {
                                    vm.call_stop(specs.get(&id));
                                }
                            }
                            specs = next_map;

                            let mut active_events: HashSet<String> = HashSet::new();
                            let mut by_event: HashMap<String, Vec<EventExtSpec>> = HashMap::new();
                            for spec in specs.values() {
                                for ev_name in &spec.events {
                                    if spec_subscribes_to(spec, ev_name) {
                                        active_events.insert(ev_name.clone());
                                        by_event
                                            .entry(ev_name.clone())
                                            .or_default()
                                            .push(spec.clone());
                                    }
                                }
                            }
                            on_subscriptions_changed(&active_events, &by_event);
                        }
                        HostCommand::Dispatch(ev) => {
                            let targets: Vec<String> = specs
                                .values()
                                .filter(|spec| {
                                    ev.target_extension_id
                                        .as_deref()
                                        .is_none_or(|t| t == spec.extension_id)
                                        && spec_subscribes_to(spec, &ev.event_type)
                                })
                                .map(|s| s.extension_id.clone())
                                .collect();
                            for ext_id in targets {
                                let Some(spec) = specs.get(&ext_id) else {
                                    continue;
                                };
                                if !vms.contains_key(&ext_id) {
                                    match LiveEventVm::create(spec) {
                                        Ok(vm) => {
                                            vms.insert(ext_id.clone(), vm);
                                        }
                                        Err(e) => {
                                            tracing::warn!(
                                                diag_logged = true,
                                                ext = %ext_id,
                                                error = %e,
                                                "failed to initialize stateful event VM"
                                            );
                                            mioclip_core::diag_log::warn(
                                                &format!("ext:{ext_id}"),
                                                &format!("event VM init failed: {e}"),
                                            );
                                            continue;
                                        }
                                    }
                                }
                                let failed = if let Some(vm) = vms.get_mut(&ext_id) {
                                    match vm.dispatch(spec, &ev) {
                                        Ok(()) => {
                                            vm.events_since_gc =
                                                vm.events_since_gc.saturating_add(1);
                                            if vm.events_since_gc >= GC_EVERY_N_EVENTS {
                                                vm.events_since_gc = 0;
                                                vm.run_gc();
                                            }
                                            None
                                        }
                                        Err(e) => Some(e.to_string()),
                                    }
                                } else {
                                    None
                                };
                                if let Some(err) = failed {
                                    tracing::warn!(
                                        diag_logged = true,
                                        ext = %ext_id,
                                        event = %ev.event_type,
                                        error = %err,
                                        "stateful event handler failed; dropping VM"
                                    );
                                    mioclip_core::diag_log::warn(
                                        &format!("ext:{ext_id}"),
                                        &format!("event {} failed: {err}", ev.event_type),
                                    );
                                    vms.remove(&ext_id);
                                }
                            }
                        }
                        HostCommand::Gc => {
                            for vm in vms.values_mut() {
                                vm.events_since_gc = 0;
                                vm.run_gc();
                            }
                        }
                        HostCommand::Flush(ack) => {
                            let _ = ack.try_send(());
                        }
                        HostCommand::Shutdown => {
                            break;
                        }
                    }
                }
                for (id, vm) in vms.drain() {
                    vm.call_stop(specs.get(&id));
                }
            });
        match spawned {
            Ok(handle) => Self {
                tx: Mutex::new(Some(tx)),
                shutdown_flag,
                handle: Mutex::new(Some(handle)),
            },
            Err(e) => {
                tracing::warn!(error = %e, "failed to spawn mioclip-ext-events thread; event host disabled");
                Self {
                    tx: Mutex::new(None),
                    shutdown_flag,
                    handle: Mutex::new(None),
                }
            }
        }
    }

    pub fn sync_extensions(&self, specs: Vec<EventExtSpec>) {
        if let Some(tx) = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            let _ = tx.send(HostCommand::SyncExtensions(specs));
        }
    }

    pub fn dispatch_event(&self, event: ExtensionEvent) {
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.try_send(event_to_cmd(event));
        }
    }

    pub fn collect_garbage(&self) {
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.try_send(HostCommand::Gc);
        }
    }

    pub fn flush(&self) {
        let maybe_tx = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned();
        if let Some(tx) = maybe_tx {
            let (ack_tx, ack_rx) = mpsc::sync_channel(1);
            if tx.send(HostCommand::Flush(ack_tx)).is_ok() {
                let _ = ack_rx.recv();
            }
        }
    }

    pub fn shutdown(&self) {
        self.shutdown_flag.store(true, Ordering::Release);
        if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.try_send(HostCommand::Shutdown);
            drop(tx);
        }
        if let Some(handle) = self.handle.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
    }
}

fn event_to_cmd(event: ExtensionEvent) -> HostCommand {
    HostCommand::Dispatch(event)
}

impl Drop for ExtensionEventHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_bridge::{HostActionBridge, register_host_action_bridge};

    #[test]
    fn stateful_event_vm_retains_state_enforces_entitlements_and_runs_lifecycle() {
        let root = std::env::temp_dir().join(format!("mioclip_evhost_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let storage_dir = root.join("local").join("storage");
        let sync_dir = root.join("sync").join("storage");
        let secret_dir = root.join("local").join("secret_storage");
        let data_dir = root.join("local").join("data");

        let sub_log: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sub_log_cb = Arc::clone(&sub_log);
        let host = ExtensionEventHost::spawn(Box::new(move |active, _| {
            let mut list: Vec<String> = active.iter().cloned().collect();
            list.sort();
            *sub_log_cb.lock().unwrap() = list;
        }));

        let script = r#"
let seenCount = 0;
let started = false;
module.exports = {
  onStart() {
    started = true;
    mioclip.storage.set("started", true);
  },
  onEvent(ev) {
    if (ev.type === "clipboard.change") {
      seenCount += 1;
      mioclip.storage.set("count", seenCount);
      mioclip.storage.set("lastText", ev.text || "");
      mioclip.notifyUI({ type: ev.type, count: seenCount });
    }
  },
  onStop() {
    mioclip.storage.set("stopped", true);
  }
};
"#;

        // 1. Without "clipboard" entitlement, extension must NOT subscribe or execute.
        let unauthorized = EventExtSpec {
            extension_id: "com.test.noent".into(),
            fingerprint: "v1".into(),
            script_source: ScriptSource::Inline(script.to_owned()),
            base_dir: None,
            events: vec!["clipboard.change".into()],
            entitlements: vec![],
            options: HashMap::new(),
            boolean_options: HashSet::new(),
            number_options: HashSet::new(),
            storage_dir: Some(storage_dir.clone()),
            sync_storage_dir: Some(sync_dir.clone()),
            secret_storage_dir: Some(secret_dir.clone()),
            data_dir: Some(data_dir.clone()),
        };
        host.sync_extensions(vec![unauthorized]);
        host.dispatch_event(ExtensionEvent {
            event_type: "clipboard.change".into(),
            payload: serde_json::json!({ "text": "blocked" }),
            target_extension_id: None,
        });
        host.flush();
        assert!(sub_log.lock().unwrap().is_empty());
        assert_eq!(
            crate::storage::get(&storage_dir, "com.test.noent", "count").unwrap(),
            serde_json::Value::Null
        );

        // 2. With "clipboard" entitlement, VM keeps state across events and runs onStop on shutdown.
        let authorized = EventExtSpec {
            extension_id: "com.test.ev".into(),
            fingerprint: "v1".into(),
            script_source: ScriptSource::Inline(script.to_owned()),
            base_dir: None,
            events: vec!["clipboard.change".into()],
            entitlements: vec!["clipboard".into()],
            options: HashMap::new(),
            boolean_options: HashSet::new(),
            number_options: HashSet::new(),
            storage_dir: Some(storage_dir.clone()),
            sync_storage_dir: Some(sync_dir.clone()),
            secret_storage_dir: Some(secret_dir.clone()),
            data_dir: Some(data_dir.clone()),
        };
        host.sync_extensions(vec![authorized]);
        host.dispatch_event(ExtensionEvent {
            event_type: "clipboard.change".into(),
            payload: serde_json::json!({ "text": "first" }),
            target_extension_id: None,
        });
        host.dispatch_event(ExtensionEvent {
            event_type: "clipboard.change".into(),
            payload: serde_json::json!({ "text": "second" }),
            target_extension_id: None,
        });
        host.flush();
        host.collect_garbage();
        host.flush();
        assert_eq!(
            *sub_log.lock().unwrap(),
            vec!["clipboard.change".to_string()]
        );
        assert_eq!(
            crate::storage::get(&storage_dir, "com.test.ev", "started").unwrap(),
            serde_json::json!(true)
        );
        assert_eq!(
            crate::storage::get(&storage_dir, "com.test.ev", "count").unwrap(),
            serde_json::json!(2)
        );
        assert_eq!(
            crate::storage::get(&storage_dir, "com.test.ev", "lastText").unwrap(),
            serde_json::json!("second")
        );

        host.dispatch_event(ExtensionEvent {
            event_type: "clipboard.change".into(),
            payload: serde_json::json!({ "text": "third" }),
            target_extension_id: None,
        });
        host.flush();
        assert_eq!(
            crate::storage::get(&storage_dir, "com.test.ev", "count").unwrap(),
            serde_json::json!(3)
        );
        assert_eq!(
            crate::storage::get(&storage_dir, "com.test.ev", "lastText").unwrap(),
            serde_json::json!("third")
        );

        host.shutdown();
        assert_eq!(
            crate::storage::get(&storage_dir, "com.test.ev", "stopped").unwrap(),
            serde_json::json!(true)
        );
        let _ = std::fs::remove_dir_all(&root);
        let _ = register_host_action_bridge as fn(Arc<dyn HostActionBridge>);
    }

    #[test]
    fn fs_remove_is_confined_to_extension_data_dir_and_cache_dir() {
        let root = std::env::temp_dir().join(format!("mioclip_fs_rm_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let data_root = root.join("local").join("data");
        let outside = root.join("outside.txt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&outside, b"keep").unwrap();

        let ext_data = crate::storage::extension_data_dir(&data_root, "com.test.rm");
        std::fs::create_dir_all(&ext_data).unwrap();
        let inside = ext_data.join("thumb.png");
        std::fs::write(&inside, b"img").unwrap();

        crate::with_extension_scope(None, None, Some(data_root), "com.test.rm".into(), || {
            assert!(crate::fs_ops::remove_file(&outside.to_string_lossy()).is_err());
            assert!(outside.exists());
            assert!(crate::fs_ops::remove_file(&inside.to_string_lossy()).unwrap());
            assert!(!inside.exists());
            assert!(!crate::fs_ops::remove_file(&inside.to_string_lossy()).unwrap());
        });
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn host_action_bridge_receives_write_image_paste_trigger_and_notify() {
        #[derive(Default)]
        struct Recorded {
            images: Vec<PathBuf>,
            pastes: Vec<(isize, PasteShortcut)>,
            triggers: Vec<(String, isize)>,
            notifies: Vec<(String, serde_json::Value)>,
        }
        struct MockBridge(Arc<Mutex<Recorded>>);
        impl HostActionBridge for MockBridge {
            fn write_clipboard_image(&self, path: &std::path::Path) -> bool {
                self.0.lock().unwrap().images.push(path.to_path_buf());
                true
            }
            fn focus_and_paste(&self, target_hwnd: isize, shortcut: PasteShortcut) -> bool {
                self.0.lock().unwrap().pastes.push((target_hwnd, shortcut));
                true
            }
            fn trigger_actions(&self, text: String, target_hwnd: isize) -> bool {
                self.0.lock().unwrap().triggers.push((text, target_hwnd));
                true
            }
            fn notify_ui(&self, extension_id: &str, payload: serde_json::Value) -> bool {
                self.0
                    .lock()
                    .unwrap()
                    .notifies
                    .push((extension_id.to_owned(), payload));
                true
            }
        }

        let rec = Arc::new(Mutex::new(Recorded::default()));
        let bridge: Arc<dyn HostActionBridge> = Arc::new(MockBridge(Arc::clone(&rec)));
        let opts = HashMap::new();
        let inv = crate::javascript::tests_net_ui_inv_helper(&opts);
        let script = ScriptSource::Inline(
            r#"
const okImg = mioclip.clipboard.writeImage("C:\\temp\\a.png");
const okPaste = mioclip.paste();
const okTrig = mioclip.triggerActions("hello");
const okNotify = mioclip.notifyUI({ kind: "refresh" });
return JSON.stringify({ okImg, okPaste, okTrig, okNotify });
"#
            .to_owned(),
        );
        let out = crate::with_extension_scope(None, None, None, "com.test.bridge".into(), || {
            crate::host_bridge::with_host_action_bridge(bridge, || {
                crate::host_bridge::with_target_hwnd(99, || {
                    super::super::run_outcome(&script, None, Some("com.test.bridge"), &inv).unwrap()
                })
            })
        });
        let val: serde_json::Value = serde_json::from_str(out.text.as_deref().unwrap()).unwrap();
        assert_eq!(val["okImg"], true);
        assert_eq!(val["okPaste"], true);
        assert_eq!(val["okTrig"], true);
        assert_eq!(val["okNotify"], true);
        let st = rec.lock().unwrap();
        assert_eq!(st.images.len(), 1);
        assert_eq!(st.pastes.len(), 1);
        assert_eq!(st.pastes[0].0, 99);
        assert_eq!(st.triggers, vec![("hello".to_owned(), 99)]);
        assert_eq!(
            st.notifies,
            vec![(
                "com.test.bridge".to_owned(),
                serde_json::json!({ "kind": "refresh" })
            )]
        );
    }
}
