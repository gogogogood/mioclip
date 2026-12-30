//! UTF-8 `mioclip.fs` and isolated KV `mioclip.storage` (`local`/`sync`/`secret`) bindings.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rquickjs::{Ctx, Function, Object};

use crate::ExecError;

fn bump_hash_file_deadline(deadline_ms: &AtomicU64, started: Instant) {
    let cap_ms =
        (crate::crypto_ops::HASH_FILE_TIMEOUT + Duration::from_secs(10)).as_millis() as u64;
    let next_ms = ((started.elapsed() + Duration::from_secs(10)).as_millis() as u64).min(cap_ms);
    deadline_ms.fetch_max(next_ms, Ordering::Relaxed);
}

pub(super) fn register_fs_and_storage_bindings<'js>(
    ctx: &Ctx<'js>,
    globals: &Object<'js>,
    deadline_ms: &Arc<AtomicU64>,
    started: Instant,
) -> Result<(), ExecError> {
    // 7b. Native fs (minimal cross-platform UTF-8 text I/O)
    let fs_exists_fn = Function::new(ctx.clone(), |path: String| -> String {
        match crate::fs_ops::exists(&path) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_read_fn = Function::new(ctx.clone(), |path: String| -> String {
        match crate::fs_ops::read_text(&path) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_write_fn = Function::new(ctx.clone(), |path: String, content: String| -> String {
        match crate::fs_ops::write_text(&path, &content) {
            Ok(()) => serde_json::json!({ "ok": true }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_append_fn = Function::new(ctx.clone(), |path: String, content: String| -> String {
        match crate::fs_ops::append_text(&path, &content) {
            Ok(()) => serde_json::json!({ "ok": true }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_remove_fn = Function::new(ctx.clone(), |path: String| -> String {
        match crate::fs_ops::remove_file(&path) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_read_b64_fn = Function::new(ctx.clone(), |path: String| -> String {
        match crate::fs_ops::read_base64(&path) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_write_b64_fn = Function::new(ctx.clone(), |path: String, b64: String| -> String {
        match crate::fs_ops::write_base64(&path, &b64) {
            Ok(n) => serde_json::json!({ "ok": true, "bytes": n }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_stat_fn = Function::new(ctx.clone(), |path: String| -> String {
        match crate::fs_ops::stat(&path) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_read_dir_fn = Function::new(ctx.clone(), |path: String, opts_json: String| -> String {
        let opts: crate::fs_ops::ReadDirOptions = if opts_json.trim().is_empty() {
            crate::fs_ops::ReadDirOptions::default()
        } else {
            match serde_json::from_str(&opts_json) {
                Ok(v) => v,
                Err(e) => {
                    return serde_json::json!({
                        "ok": false,
                        "error": format!("invalid fs.readDir options: {e}")
                    })
                    .to_string();
                }
            }
        };
        match crate::fs_ops::read_dir_with_options(&path, &opts) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_copy_file_fn = Function::new(
        ctx.clone(),
        |src: String, dst: String, overwrite: bool| -> String {
            match crate::fs_ops::copy_file(&src, &dst, overwrite) {
                Ok(n) => serde_json::json!({ "ok": true, "bytes": n }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_mkdir_fn = Function::new(ctx.clone(), |path: String| -> String {
        match crate::fs_ops::mkdir(&path) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_rename_fn = Function::new(
        ctx.clone(),
        |src: String, dst: String, overwrite: bool| -> String {
            match crate::fs_ops::rename(&src, &dst, overwrite) {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let fs_trash_fn = Function::new(ctx.clone(), |path: String| -> String {
        match crate::fs_ops::trash(&path) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let archive_zip_fn = Function::new(
        ctx.clone(),
        |sources_json: String, dest_path: String, opts_json: String| -> String {
            let sources: Vec<crate::archive_ops::ZipSourceInput> =
                match serde_json::from_str(&sources_json) {
                    Ok(v) => v,
                    Err(e) => {
                        return serde_json::json!({
                            "ok": false,
                            "error": format!("invalid archive.zip sources: {e}")
                        })
                        .to_string();
                    }
                };
            let opts: crate::archive_ops::ZipOptions = if opts_json.trim().is_empty() {
                Default::default()
            } else {
                match serde_json::from_str(&opts_json) {
                    Ok(v) => v,
                    Err(e) => {
                        return serde_json::json!({
                            "ok": false,
                            "error": format!("invalid archive.zip options: {e}")
                        })
                        .to_string();
                    }
                }
            };
            match crate::archive_ops::zip_paths(&sources, &dest_path, &opts) {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let archive_unzip_fn = Function::new(
        ctx.clone(),
        |zip_path: String, dest_dir: String, opts_json: String| -> String {
            let opts: crate::archive_ops::UnzipOptions = if opts_json.trim().is_empty() {
                Default::default()
            } else {
                match serde_json::from_str(&opts_json) {
                    Ok(v) => v,
                    Err(e) => {
                        return serde_json::json!({
                            "ok": false,
                            "error": format!("invalid archive.unzip options: {e}")
                        })
                        .to_string();
                    }
                }
            };
            match crate::archive_ops::unzip_to_dir(&zip_path, &dest_dir, &opts) {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let archive_list_fn = Function::new(ctx.clone(), |zip_path: String| -> String {
        match crate::archive_ops::list_zip(&zip_path) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_exists", fs_exists_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_read_text", fs_read_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_write_text", fs_write_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_append_text", fs_append_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_remove", fs_remove_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_read_base64", fs_read_b64_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_write_base64", fs_write_b64_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_stat", fs_stat_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_read_dir", fs_read_dir_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_copy_file", fs_copy_file_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_mkdir", fs_mkdir_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_rename", fs_rename_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_fs_trash", fs_trash_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_archive_zip", archive_zip_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_archive_unzip", archive_unzip_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_archive_list", archive_list_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let crypto_hash_fn = Function::new(
        ctx.clone(),
        |algo: String, data: String, encoding: String| -> String {
            let enc = (!encoding.trim().is_empty()).then_some(encoding.as_str());
            match crate::crypto_ops::hash(&algo, &data, enc) {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let hf_deadline = Arc::clone(deadline_ms);
    let crypto_hash_file_fn = Function::new(
        ctx.clone(),
        move |algo: String, path: String, encoding: String| -> String {
            let enc = (!encoding.trim().is_empty()).then_some(encoding.as_str());
            let res = crate::crypto_ops::hash_file(&algo, &path, enc);
            bump_hash_file_deadline(&hf_deadline, started);
            match res {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let hfm_deadline = Arc::clone(deadline_ms);
    let crypto_hash_file_multi_fn = Function::new(
        ctx.clone(),
        move |algos_json: String, path: String, encoding: String| -> String {
            let algos: Vec<String> = match serde_json::from_str(&algos_json) {
                Ok(v) => v,
                Err(e) => {
                    return serde_json::json!({
                        "ok": false,
                        "error": format!("invalid algorithms array: {e}")
                    })
                    .to_string();
                }
            };
            let algo_refs: Vec<&str> = algos.iter().map(String::as_str).collect();
            let enc = (!encoding.trim().is_empty()).then_some(encoding.as_str());
            let res = crate::crypto_ops::hash_file_multi(&algo_refs, &path, enc);
            bump_hash_file_deadline(&hfm_deadline, started);
            match res {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let crypto_hmac_fn = Function::new(
        ctx.clone(),
        |algo: String,
         key: String,
         data: String,
         encoding: String,
         key_encoding: String|
         -> String {
            let enc = (!encoding.trim().is_empty()).then_some(encoding.as_str());
            let key_enc = (!key_encoding.trim().is_empty()).then_some(key_encoding.as_str());
            match crate::crypto_ops::hmac_with_key_encoding(&algo, &key, &data, enc, key_enc) {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let crypto_uuid_fn = Function::new(ctx.clone(), || -> String {
        match crate::crypto_ops::uuid_v4() {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let crypto_rand_fn = Function::new(ctx.clone(), |len: f64, encoding: String| -> String {
        if !len.is_finite() || len < 1.0 {
            return serde_json::json!({ "ok": false, "error": "len must be a positive integer" })
                .to_string();
        }
        let enc = (!encoding.trim().is_empty()).then_some(encoding.as_str());
        match crate::crypto_ops::random_bytes(len.floor() as usize, enc) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_crypto_hash", crypto_hash_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_crypto_hash_file", crypto_hash_file_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set(
            "__mioclip_native_crypto_hash_file_multi",
            crypto_hash_file_multi_fn,
        )
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_crypto_hmac", crypto_hmac_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_crypto_uuid", crypto_uuid_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_crypto_random_bytes", crypto_rand_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let image_info_fn = Function::new(ctx.clone(), |path: String| -> String {
        match crate::image_ops::info(&path) {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let image_process_fn = Function::new(
        ctx.clone(),
        |src: String, dst: String, opts_json: String| -> String {
            let opts: crate::image_ops::ImageProcessOptions = if opts_json.trim().is_empty() {
                crate::image_ops::ImageProcessOptions::default()
            } else {
                match serde_json::from_str(&opts_json) {
                    Ok(v) => v,
                    Err(e) => {
                        return serde_json::json!({
                            "ok": false,
                            "error": format!("invalid image.process options: {e}")
                        })
                        .to_string();
                    }
                }
            };
            match crate::image_ops::process(&src, &dst, &opts) {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let image_scan_codes_fn =
        Function::new(ctx.clone(), |path: String, opts_json: String| -> String {
            let opts: crate::image_ops::ScanCodesOptions = if opts_json.trim().is_empty() {
                crate::image_ops::ScanCodesOptions::default()
            } else {
                match serde_json::from_str(&opts_json) {
                    Ok(v) => v,
                    Err(e) => {
                        return serde_json::json!({
                            "ok": false,
                            "error": format!("invalid image.scanCodes options: {e}")
                        })
                        .to_string();
                    }
                }
            };
            match crate::image_ops::scan_codes(&path, &opts) {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        })
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_image_info", image_info_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_image_process", image_process_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_image_scan_codes", image_scan_codes_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let text_segment_fn = Function::new(
        ctx.clone(),
        |text: String,
         lang: String,
         granularity: String,
         detailed: bool,
         keep_punctuation: bool|
         -> String {
            let lang_opt = (!lang.trim().is_empty()).then_some(lang.as_str());
            let gran_opt = (!granularity.trim().is_empty()).then_some(granularity.as_str());
            match crate::text_ops::segment_with_options(
                &text,
                crate::text_ops::SegmentOptions {
                    lang: lang_opt,
                    granularity: gran_opt,
                    keep_punctuation,
                },
            ) {
                Ok(items) => {
                    if detailed {
                        serde_json::json!({ "ok": true, "value": items }).to_string()
                    } else {
                        let words: Vec<String> = items.into_iter().map(|i| i.text).collect();
                        serde_json::json!({ "ok": true, "value": words }).to_string()
                    }
                }
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_text_segment", text_segment_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let text_pinyin_match_fn = Function::new(ctx.clone(), |text: String, query: String| -> bool {
        let q = crate::pinyin_ops::clamp_utf8_bytes(&query, crate::pinyin_ops::MAX_QUERY_BYTES);
        let t = crate::pinyin_ops::clamp_utf8_bytes(&text, crate::pinyin_ops::MAX_TEXT_BYTES);
        crate::pinyin_ops::is_match(t, q)
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let text_pinyin_filter_fn =
        Function::new(ctx.clone(), |items_json: String, query: String| -> String {
            let q = crate::pinyin_ops::clamp_utf8_bytes(&query, crate::pinyin_ops::MAX_QUERY_BYTES);
            let raw_items: Vec<String> = match serde_json::from_str(&items_json) {
                Ok(v) => v,
                Err(e) => {
                    return serde_json::json!({
                        "ok": false,
                        "error": format!("invalid text.pinyinFilter items: {e}")
                    })
                    .to_string();
                }
            };
            if raw_items.len() > crate::pinyin_ops::MAX_FILTER_ITEMS {
                return serde_json::json!({
                    "ok": false,
                    "error": format!(
                        "text.pinyinFilter exceeds max item limit of {}",
                        crate::pinyin_ops::MAX_FILTER_ITEMS
                    )
                })
                .to_string();
            }
            let clamped: Vec<&str> = raw_items
                .iter()
                .map(|s| crate::pinyin_ops::clamp_utf8_bytes(s, crate::pinyin_ops::MAX_TEXT_BYTES))
                .collect();
            let indices = crate::pinyin_ops::filter_indices(&clamped, q);
            serde_json::json!({ "ok": true, "value": indices }).to_string()
        })
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_text_pinyin_match", text_pinyin_match_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_text_pinyin_filter", text_pinyin_filter_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    // 7c. Native storage (per-extension local KV cache with TTL + syncable JSON store + OS-encrypted secret store)
    type MemStorageMap = std::collections::BTreeMap<String, (serde_json::Value, Option<u64>)>;
    let mem_local: Rc<RefCell<MemStorageMap>> =
        Rc::new(RefCell::new(std::collections::BTreeMap::new()));
    let mem_sync: Rc<RefCell<MemStorageMap>> =
        Rc::new(RefCell::new(std::collections::BTreeMap::new()));
    let mem_secret: Rc<RefCell<MemStorageMap>> =
        Rc::new(RefCell::new(std::collections::BTreeMap::new()));
    let now_secs = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    };
    let storage_target = |scope: &str| match scope {
        "sync" => crate::current_sync_storage_target(),
        "secret" => crate::current_secret_storage_target(),
        _ => crate::current_storage_target(),
    };
    let mem_for = |scope: &str,
                   local: &Rc<RefCell<MemStorageMap>>,
                   sync: &Rc<RefCell<MemStorageMap>>,
                   secret: &Rc<RefCell<MemStorageMap>>| match scope {
        "sync" => Rc::clone(sync),
        "secret" => Rc::clone(secret),
        _ => Rc::clone(local),
    };
    let (ml_get, ms_get, msec_get) = (
        Rc::clone(&mem_local),
        Rc::clone(&mem_sync),
        Rc::clone(&mem_secret),
    );
    let st_get_fn = Function::new(ctx.clone(), move |scope: String, key: String| -> String {
        let res = if let Some((dir, ext_id)) = storage_target(&scope) {
            if scope == "secret" {
                crate::storage::secret_get(&dir, &ext_id, &key)
            } else {
                crate::storage::get(&dir, &ext_id, &key)
            }
        } else {
            let target_mem = mem_for(&scope, &ml_get, &ms_get, &msec_get);
            let mut map = target_mem.borrow_mut();
            let now = now_secs();
            map.retain(|_, (_, exp)| exp.is_none_or(|e| e > now));
            Ok(map
                .get(&key)
                .map(|(v, _)| v.clone())
                .unwrap_or(serde_json::Value::Null))
        };
        match res {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let (ml_all, ms_all, msec_all) = (
        Rc::clone(&mem_local),
        Rc::clone(&mem_sync),
        Rc::clone(&mem_secret),
    );
    let st_get_all_fn = Function::new(ctx.clone(), move |scope: String| -> String {
        let res = if let Some((dir, ext_id)) = storage_target(&scope) {
            if scope == "secret" {
                crate::storage::secret_get_all(&dir, &ext_id).map(serde_json::Value::Object)
            } else {
                crate::storage::get_all(&dir, &ext_id).map(serde_json::Value::Object)
            }
        } else {
            let target_mem = mem_for(&scope, &ml_all, &ms_all, &msec_all);
            let mut map = target_mem.borrow_mut();
            let now = now_secs();
            map.retain(|_, (_, exp)| exp.is_none_or(|e| e > now));
            let mut obj = serde_json::Map::with_capacity(map.len());
            for (k, (v, _)) in map.iter() {
                obj.insert(k.clone(), v.clone());
            }
            Ok(serde_json::Value::Object(obj))
        };
        match res {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let (ml_set, ms_set, msec_set) = (
        Rc::clone(&mem_local),
        Rc::clone(&mem_sync),
        Rc::clone(&mem_secret),
    );
    let st_set_fn = Function::new(
        ctx.clone(),
        move |scope: String, key: String, value_json: String, ttl_secs: f64| -> String {
            let val: serde_json::Value = match serde_json::from_str(&value_json) {
                Ok(v) => v,
                Err(e) => {
                    return serde_json::json!({ "ok": false, "error": e.to_string() }).to_string();
                }
            };
            let ttl = if scope == "local" && ttl_secs.is_finite() && ttl_secs >= 0.0 {
                Some(ttl_secs.floor() as u64)
            } else {
                None
            };
            let res = if let Some((dir, ext_id)) = storage_target(&scope) {
                if scope == "secret" {
                    crate::storage::secret_set(&dir, &ext_id, &key, val)
                } else {
                    crate::storage::set(&dir, &ext_id, &key, val, ttl)
                }
            } else {
                let target_mem = mem_for(&scope, &ml_set, &ms_set, &msec_set);
                let mut map = target_mem.borrow_mut();
                if ttl == Some(0) {
                    map.remove(&key);
                } else {
                    map.insert(key, (val, ttl.map(|s| now_secs().saturating_add(s))));
                }
                Ok(())
            };
            match res {
                Ok(()) => serde_json::json!({ "ok": true }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let (ml_sm, ms_sm, msec_sm) = (
        Rc::clone(&mem_local),
        Rc::clone(&mem_sync),
        Rc::clone(&mem_secret),
    );
    let st_set_many_fn = Function::new(
        ctx.clone(),
        move |scope: String, entries_json: String, ttl_secs: f64| -> String {
            let entries: serde_json::Map<String, serde_json::Value> =
                match serde_json::from_str(&entries_json) {
                    Ok(serde_json::Value::Object(m)) => m,
                    Ok(_) => {
                        return serde_json::json!({
                            "ok": false,
                            "error": "storage.set object argument must be a plain JSON object"
                        })
                        .to_string();
                    }
                    Err(e) => {
                        return serde_json::json!({ "ok": false, "error": e.to_string() })
                            .to_string();
                    }
                };
            let ttl = if scope == "local" && ttl_secs.is_finite() && ttl_secs >= 0.0 {
                Some(ttl_secs.floor() as u64)
            } else {
                None
            };
            let res = if let Some((dir, ext_id)) = storage_target(&scope) {
                if scope == "secret" {
                    crate::storage::secret_set_many(&dir, &ext_id, &entries)
                } else {
                    crate::storage::set_many(&dir, &ext_id, &entries, ttl)
                }
            } else {
                let target_mem = mem_for(&scope, &ml_sm, &ms_sm, &msec_sm);
                let mut map = target_mem.borrow_mut();
                let exp = ttl.map(|s| now_secs().saturating_add(s));
                for (k, v) in entries {
                    if ttl == Some(0) {
                        map.remove(&k);
                    } else {
                        map.insert(k, (v, exp));
                    }
                }
                Ok(())
            };
            match res {
                Ok(()) => serde_json::json!({ "ok": true }).to_string(),
                Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
            }
        },
    )
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let (ml_rm, ms_rm, msec_rm) = (
        Rc::clone(&mem_local),
        Rc::clone(&mem_sync),
        Rc::clone(&mem_secret),
    );
    let st_rm_fn = Function::new(ctx.clone(), move |scope: String, key: String| -> String {
        let res = if let Some((dir, ext_id)) = storage_target(&scope) {
            if scope == "secret" {
                crate::storage::secret_remove(&dir, &ext_id, &key)
            } else {
                crate::storage::remove(&dir, &ext_id, &key)
            }
        } else {
            let target_mem = mem_for(&scope, &ml_rm, &ms_rm, &msec_rm);
            Ok(target_mem.borrow_mut().remove(&key).is_some())
        };
        match res {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let (ml_clr, ms_clr, msec_clr) = (
        Rc::clone(&mem_local),
        Rc::clone(&mem_sync),
        Rc::clone(&mem_secret),
    );
    let st_clr_fn = Function::new(ctx.clone(), move |scope: String| -> String {
        let res = if let Some((dir, ext_id)) = storage_target(&scope) {
            if scope == "secret" {
                crate::storage::secret_clear(&dir, &ext_id)
            } else {
                crate::storage::clear(&dir, &ext_id)
            }
        } else {
            let target_mem = mem_for(&scope, &ml_clr, &ms_clr, &msec_clr);
            target_mem.borrow_mut().clear();
            Ok(())
        };
        match res {
            Ok(()) => serde_json::json!({ "ok": true }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let (ml_keys, ms_keys, msec_keys) = (
        Rc::clone(&mem_local),
        Rc::clone(&mem_sync),
        Rc::clone(&mem_secret),
    );
    let st_keys_fn = Function::new(ctx.clone(), move |scope: String| -> String {
        let res = if let Some((dir, ext_id)) = storage_target(&scope) {
            if scope == "secret" {
                crate::storage::secret_keys(&dir, &ext_id)
            } else {
                crate::storage::keys(&dir, &ext_id)
            }
        } else {
            let target_mem = mem_for(&scope, &ml_keys, &ms_keys, &msec_keys);
            let mut map = target_mem.borrow_mut();
            let now = now_secs();
            map.retain(|_, (_, exp)| exp.is_none_or(|e| e > now));
            Ok(map.keys().cloned().collect())
        };
        match res {
            Ok(v) => serde_json::json!({ "ok": true, "value": v }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_storage_get", st_get_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_storage_get_all", st_get_all_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_storage_set", st_set_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_storage_set_many", st_set_many_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_storage_remove", st_rm_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_storage_clear", st_clr_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_storage_keys", st_keys_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    let legacy_get_all_fn = Function::new(ctx.clone(), || -> String {
        let value = match (
            crate::current_extension_id(),
            crate::host_bridge::current_host_action_bridge(),
        ) {
            (Some(ext_id), Some(bridge)) => bridge.get_legacy_extension_options(&ext_id),
            _ => std::collections::HashMap::new(),
        };
        serde_json::json!({ "ok": true, "value": value }).to_string()
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    let legacy_clear_fn = Function::new(ctx.clone(), |keys_json: String| -> String {
        let trimmed = keys_json.trim();
        let filter: Option<Vec<String>> = if trimmed.is_empty() || trimmed == "null" {
            None
        } else {
            match serde_json::from_str::<Vec<String>>(trimmed) {
                Ok(list) => Some(list),
                Err(e) => {
                    return serde_json::json!({
                        "ok": false,
                        "error": format!("invalid legacyOptions.clear keys: {e}")
                    })
                    .to_string();
                }
            }
        };
        let res = match (
            crate::current_extension_id(),
            crate::host_bridge::current_host_action_bridge(),
        ) {
            (Some(ext_id), Some(bridge)) => {
                bridge.clear_legacy_extension_options(&ext_id, filter.as_deref())
            }
            _ => Ok(0),
        };
        match res {
            Ok(count) => serde_json::json!({ "ok": true, "value": count }).to_string(),
            Err(e) => serde_json::json!({ "ok": false, "error": e }).to_string(),
        }
    })
    .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_legacy_options_get_all", legacy_get_all_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;
    globals
        .set("__mioclip_native_legacy_options_clear", legacy_clear_fn)
        .map_err(|e| ExecError::JavaScript(e.to_string()))?;

    Ok(())
}
