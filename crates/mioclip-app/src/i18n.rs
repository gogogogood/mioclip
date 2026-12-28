//! Internationalization engine with lazy-loaded JSON language packs and external pack support.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock, RwLock};
use std::time::SystemTime;

use mioclip_runtime::settings::validate_language_code;
use nsh_core::platform::Locale;
use nsh_core::prelude::{SharedString, try_global};
use serde::Deserialize;
use serde_json::Value;

const ZH_CN_JSON: &str = include_str!("../locales/zh-CN.json");
const ZH_TW_JSON: &str = include_str!("../locales/zh-TW.json");
const EN_JSON: &str = include_str!("../locales/en.json");
const DE_JSON: &str = include_str!("../locales/de.json");
const JA_JSON: &str = include_str!("../locales/ja.json");
const META_HEADER_BYTES: u64 = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageOption {
    pub code: String,
    pub name: String,
    pub is_builtin: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct LocaleMeta {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Clone)]
struct LocalePack {
    #[allow(dead_code)]
    code: String,
    #[allow(dead_code)]
    name: String,
    strings: HashMap<String, String>,
}

#[derive(Debug, Clone)]
struct ExternalPackEntry {
    code: String,
    name: String,
    path: PathBuf,
    #[allow(dead_code)]
    mtime: Option<SystemTime>,
}

#[derive(Clone, PartialEq, Eq, Default)]
struct AppLanguage {
    /// Per-surface selected language code (empty = unset, falls back to process default).
    selected_code: String,
    rev: u64,
}

static ACTIVE_SELECTION: LazyLock<RwLock<String>> = LazyLock::new(|| RwLock::new("auto".to_owned()));
static LANGUAGE_REV: AtomicU64 = AtomicU64::new(0);
static ZH_TO_EN: OnceLock<HashMap<String, String>> = OnceLock::new();
/// Single-slot cache: holds at most ONE parsed language pack in heap memory.
/// Switching languages immediately drops and frees the previous pack.
static ACTIVE_PACK: LazyLock<RwLock<Option<(String, Arc<LocalePack>)>>> =
    LazyLock::new(|| RwLock::new(None));
static EXTERNAL_INDEX: LazyLock<RwLock<Option<Vec<ExternalPackEntry>>>> =
    LazyLock::new(|| RwLock::new(None));

fn code_tag(normalized: &str) -> u8 {
    match normalized {
        "auto" => 0,
        "zh-CN" => 1,
        "en" => 2,
        _ => 3,
    }
}

fn is_builtin_code(code: &str) -> bool {
    code.eq_ignore_ascii_case("auto")
        || code.eq_ignore_ascii_case("zh-CN")
        || code.eq_ignore_ascii_case("zh-TW")
        || code.eq_ignore_ascii_case("en")
        || code.eq_ignore_ascii_case("de")
        || code.eq_ignore_ascii_case("ja")
}

fn is_traditional_chinese_tag(norm: &str) -> bool {
    matches!(norm, "zh-tw" | "zh-hk" | "zh-mo" | "zh-hant")
        || norm.starts_with("zh-hant-")
        || norm.starts_with("zh-tw-")
        || norm.starts_with("zh-hk-")
        || norm.starts_with("zh-mo-")
}

fn current_selection() -> String {
    if let Some(sig) = try_global::<AppLanguage>() {
        let state = sig.get();
        if !state.selected_code.is_empty() {
            return state.selected_code;
        }
    }
    ACTIVE_SELECTION
        .read()
        .map(|s| s.clone())
        .unwrap_or_else(|_| "auto".to_owned())
}

fn touch_reactive_language(selected_code: String) {
    let rev = LANGUAGE_REV.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    if let Some(sig) = try_global::<AppLanguage>() {
        sig.set(AppLanguage { selected_code, rev });
    }
}

fn sync_nsh_locale(normalized: &str) {
    if try_global::<AppLanguage>().is_some() {
        let next_locale = if normalized == "auto" {
            None
        } else {
            Locale::parse(normalized)
        };
        nsh_core::i18n::set_locale(next_locale);
    }
}

fn zh_to_en() -> &'static HashMap<String, String> {
    ZH_TO_EN.get_or_init(|| {
        let mut reverse = HashMap::new();
        let Ok(value) = serde_json::from_str::<Value>(ZH_CN_JSON) else {
            tracing::warn!("failed to parse embedded zh-CN.json");
            return reverse;
        };
        let Some(root) = value.as_object() else {
            tracing::warn!("embedded zh-CN.json root must be a JSON object");
            return reverse;
        };
        if let Some(strings) = root.get("strings").and_then(Value::as_object) {
            reverse.reserve(strings.len());
            for (en_key, cn_val) in strings {
                if let Some(cn) = cn_val.as_str() {
                    reverse.entry(cn.to_owned()).or_insert_with(|| en_key.clone());
                }
            }
        }
        if let Some(aliases) = root.get("_aliases").and_then(Value::as_object) {
            for (cn_alias, en_key_val) in aliases {
                if let Some(en_key) = en_key_val.as_str() {
                    reverse.insert(cn_alias.clone(), en_key.to_owned());
                }
            }
        }
        reverse
    })
}

fn extract_meta_from_header(header: &str) -> Option<LocaleMeta> {
    let key_idx = header.find("\"_meta\"")?;
    let rest = &header[key_idx + "\"_meta\"".len()..];
    let colon_idx = rest.find(':')?;
    let after_colon = rest[colon_idx + 1..].trim_start();
    if !after_colon.starts_with('{') {
        return None;
    }

    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (idx, ch) in after_colon.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let slice = &after_colon[..=idx];
                    return serde_json::from_str::<LocaleMeta>(slice).ok();
                }
            }
            _ => {}
        }
    }
    None
}

fn read_external_meta(path: &Path, stem: &str) -> ExternalPackEntry {
    let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
    let mut buf = Vec::new();
    let header_meta = File::open(path)
        .ok()
        .and_then(|file| {
            file.take(META_HEADER_BYTES).read_to_end(&mut buf).ok()?;
            let text = match std::str::from_utf8(&buf) {
                Ok(s) => s,
                Err(e) => std::str::from_utf8(&buf[..e.valid_up_to()]).ok()?,
            };
            extract_meta_from_header(text)
        });

    let code = header_meta
        .as_ref()
        .and_then(|m| m.code.as_deref())
        .and_then(validate_language_code)
        .unwrap_or_else(|| stem.to_owned());
    let name = header_meta
        .as_ref()
        .and_then(|m| m.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| code.clone());

    ExternalPackEntry {
        code,
        name,
        path: path.to_path_buf(),
        mtime,
    }
}

fn scan_external_dir(dir: &Path) -> Vec<ExternalPackEntry> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let path = item.path();
        if !path.is_file() {
            continue;
        }
        let is_json = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        if !is_json {
            continue;
        }
        let Some(raw_stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(stem) = validate_language_code(raw_stem) else {
            tracing::warn!(file = ?path, "skipping external language pack with invalid filename");
            continue;
        };
        entries.push(read_external_meta(&path, &stem));
    }
    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.code.cmp(&b.code)));
    entries
}

fn external_index() -> Vec<ExternalPackEntry> {
    if let Ok(guard) = EXTERNAL_INDEX.read()
        && let Some(cached) = guard.as_ref()
    {
        return cached.clone();
    }
    let scanned = mioclip_runtime::settings::languages_dir()
        .map(|dir| scan_external_dir(&dir))
        .unwrap_or_default();
    if let Ok(mut guard) = EXTERNAL_INDEX.write() {
        *guard = Some(scanned.clone());
    }
    scanned
}

fn find_external_entry(code: &str) -> Option<ExternalPackEntry> {
    external_index()
        .into_iter()
        .find(|entry| entry.code.eq_ignore_ascii_case(code))
}

fn has_external_pack(code: &str) -> bool {
    if let Ok(guard) = EXTERNAL_INDEX.read()
        && let Some(cached) = guard.as_ref()
    {
        return cached.iter().any(|entry| entry.code.eq_ignore_ascii_case(code));
    }
    external_index()
        .iter()
        .any(|entry| entry.code.eq_ignore_ascii_case(code))
}

fn parse_pack_json(raw: &str, fallback_code: &str, fallback_name: &str) -> Result<LocalePack, String> {
    let value: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    let Some(map) = value.as_object() else {
        return Err("language pack root must be a JSON object".to_owned());
    };

    let meta = map
        .get("_meta")
        .and_then(|v| serde_json::from_value::<LocaleMeta>(v.clone()).ok());
    let code = meta
        .as_ref()
        .and_then(|m| m.code.as_deref())
        .and_then(validate_language_code)
        .unwrap_or_else(|| fallback_code.to_owned());
    let name = meta
        .as_ref()
        .and_then(|m| m.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| fallback_name.to_owned());

    let source_map = match map.get("strings") {
        Some(Value::Object(nested)) => nested,
        _ => map,
    };

    let mut strings = HashMap::with_capacity(source_map.len());
    for (k, v) in source_map {
        if k == "_meta" {
            continue;
        }
        if let Some(text) = v.as_str() {
            strings.insert(k.clone(), text.to_owned());
        }
    }

    Ok(LocalePack {
        code,
        name,
        strings,
    })
}

fn load_pack(code: &str) -> Option<Arc<LocalePack>> {
    let cache_key = code.to_ascii_lowercase();
    if let Ok(guard) = ACTIVE_PACK.read()
        && let Some((cached_key, pack)) = guard.as_ref()
        && *cached_key == cache_key
    {
        return Some(Arc::clone(pack));
    }

    let parsed = if let Some(ext) = find_external_entry(code) {
        match std::fs::read_to_string(&ext.path) {
            Ok(raw) => match parse_pack_json(&raw, &ext.code, &ext.name) {
                Ok(pack) => Some(pack),
                Err(err) => {
                    tracing::warn!(file = ?ext.path, error = %err, "failed to parse external language pack");
                    None
                }
            },
            Err(err) => {
                tracing::warn!(file = ?ext.path, error = %err, "failed to read external language pack");
                None
            }
        }
    } else {
        None
    };

    let pack = parsed.or_else(|| match cache_key.as_str() {
        "zh-cn" => parse_pack_json(ZH_CN_JSON, "zh-CN", "简体中文")
            .map_err(|err| tracing::warn!(error = %err, "failed to parse embedded zh-CN.json"))
            .ok(),
        "zh-tw" => parse_pack_json(ZH_TW_JSON, "zh-TW", "繁體中文")
            .map_err(|err| tracing::warn!(error = %err, "failed to parse embedded zh-TW.json"))
            .ok(),
        "en" => parse_pack_json(EN_JSON, "en", "English")
            .map_err(|err| tracing::warn!(error = %err, "failed to parse embedded en.json"))
            .ok(),
        "de" => parse_pack_json(DE_JSON, "de", "Deutsch")
            .map_err(|err| tracing::warn!(error = %err, "failed to parse embedded de.json"))
            .ok(),
        "ja" => parse_pack_json(JA_JSON, "ja", "日本語")
            .map_err(|err| tracing::warn!(error = %err, "failed to parse embedded ja.json"))
            .ok(),
        _ => None,
    })?;

    let arc = Arc::new(pack);
    if let Ok(mut guard) = ACTIVE_PACK.write() {
        *guard = Some((cache_key, Arc::clone(&arc)));
    }
    Some(arc)
}

fn system_locale_tag() -> String {
    mioclip_core::system_language()
}

fn resolve_locale_tag(sys_tag: &str, externals: &[ExternalPackEntry]) -> String {
    let norm = sys_tag.trim().replace('_', "-").to_ascii_lowercase();
    if let Some(ext) = externals
        .iter()
        .find(|entry| entry.code.eq_ignore_ascii_case(&norm))
    {
        return ext.code.clone();
    }
    if is_traditional_chinese_tag(&norm) {
        return "zh-TW".to_owned();
    }
    if norm.starts_with("zh") {
        return "zh-CN".to_owned();
    }
    if norm.starts_with("ja") {
        return "ja".to_owned();
    }
    if norm.starts_with("de") {
        return "de".to_owned();
    }
    let base = norm.split('-').next().unwrap_or(&norm);
    if !base.is_empty() {
        let prefix = format!("{base}-");
        if let Some(ext) = externals.iter().find(|entry| {
            entry.code.eq_ignore_ascii_case(base)
                || entry.code.to_ascii_lowercase().starts_with(&prefix)
        }) {
            return ext.code.clone();
        }
    }
    "en".to_owned()
}

fn resolve_auto_locale() -> String {
    let sys_tag = system_locale_tag();
    let externals = external_index();
    resolve_locale_tag(&sys_tag, &externals)
}

fn normalize_selection_with_externals(raw: &str, externals: &[ExternalPackEntry]) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "0" || trimmed.eq_ignore_ascii_case("auto") {
        return "auto".to_owned();
    }
    let lowered = trimmed.replace('_', "-").to_ascii_lowercase();
    if let Some(ext) = externals
        .iter()
        .find(|entry| entry.code.eq_ignore_ascii_case(&lowered))
    {
        return ext.code.clone();
    }
    if is_traditional_chinese_tag(&lowered) {
        return "zh-TW".to_owned();
    }
    match lowered.as_str() {
        "1" | "zh" | "zh-cn" => "zh-CN".to_owned(),
        "2" | "en" => "en".to_owned(),
        "de" => "de".to_owned(),
        "ja" => "ja".to_owned(),
        _ if lowered.starts_with("zh-") => "zh-CN".to_owned(),
        _ if lowered.starts_with("de-") => "de".to_owned(),
        _ if lowered.starts_with("ja-") => "ja".to_owned(),
        _ if lowered.starts_with("en-") => "en".to_owned(),
        _ => {
            let base = lowered.split('-').next().unwrap_or(&lowered);
            if !base.is_empty() {
                let prefix = format!("{base}-");
                if let Some(ext) = externals.iter().find(|entry| {
                    entry.code.eq_ignore_ascii_case(base)
                        || entry.code.to_ascii_lowercase().starts_with(&prefix)
                }) {
                    return ext.code.clone();
                }
            }
            validate_language_code(&lowered).unwrap_or_else(|| "auto".to_owned())
        }
    }
}

/// Reactive legacy language tag (`0` = auto, `1` = zh-CN, `2` = en, `3` = other).
/// Reading this inside a reactive closure subscribes to ALL language switches on this surface.
pub fn language() -> u8 {
    code_tag(current_selection().as_str())
}

/// Currently selected language setting (`"auto"`, `"zh-CN"`, `"zh-TW"`, `"en"`, `"de"`, `"ja"`, or external code).
pub fn selected_language_code() -> String {
    current_selection()
}

/// Resolved concrete active locale (never `"auto"`).
pub fn active_locale() -> String {
    let sel = current_selection();
    if sel == "auto" {
        resolve_auto_locale()
    } else {
        sel
    }
}

pub fn set_language(lang: u8) {
    let code = match lang {
        1 => "zh-CN",
        2 => "en",
        _ => "auto",
    };
    set_language_code(code);
}

pub fn set_language_code(code: &str) {
    let externals = external_index();
    let normalized = normalize_selection_with_externals(code, &externals);
    let surface_changed = if let Some(sig) = try_global::<AppLanguage>() {
        sig.get_untracked().selected_code != normalized
    } else {
        false
    };
    let global_changed = match ACTIVE_SELECTION.write() {
        Ok(mut guard) => {
            if *guard == normalized {
                false
            } else {
                *guard = normalized.clone();
                true
            }
        }
        Err(_) => false,
    };

    // Release cached pack immediately when switching to built-in zh-CN / en (no pack needed).
    let resolved = if normalized == "auto" {
        resolve_locale_tag(&system_locale_tag(), &externals)
    } else {
        normalized.clone()
    };
    let resolved_lower = resolved.to_ascii_lowercase();
    let needs_pack = (resolved_lower != "zh-cn" && resolved_lower != "en")
        || has_external_pack(&resolved);
    if !needs_pack {
        if let Ok(mut guard) = ACTIVE_PACK.write()
            && guard
                .as_ref()
                .is_some_and(|(k, _)| k.eq_ignore_ascii_case("zh-cn") || k.eq_ignore_ascii_case("en") || global_changed)
        {
            *guard = None;
        }
    } else if let Ok(mut guard) = ACTIVE_PACK.write()
        && guard
            .as_ref()
            .is_some_and(|(k, _)| *k != resolved_lower && try_global::<AppLanguage>().is_none())
    {
        *guard = None;
    }

    if surface_changed || (try_global::<AppLanguage>().is_some() && global_changed) {
        sync_nsh_locale(&normalized);
        touch_reactive_language(normalized);
    } else if try_global::<AppLanguage>().is_some() && global_changed {
        sync_nsh_locale(&normalized);
    }
}

pub fn is_chinese() -> bool {
    active_locale() == "zh-CN"
}

pub fn english() -> bool {
    !active_locale().to_ascii_lowercase().starts_with("zh")
}

/// Returns built-in languages plus any external JSON packs discovered under `languages_dir()`.
/// Only lightweight `_meta` headers are inspected for external packs.
pub fn available_languages() -> Vec<LanguageOption> {
    let auto_label = tr("跟随系统", "Follow System");
    let mut list = vec![
        LanguageOption {
            code: "auto".to_owned(),
            name: auto_label,
            is_builtin: true,
        },
        LanguageOption {
            code: "zh-CN".to_owned(),
            name: "简体中文".to_owned(),
            is_builtin: true,
        },
        LanguageOption {
            code: "zh-TW".to_owned(),
            name: "繁體中文".to_owned(),
            is_builtin: true,
        },
        LanguageOption {
            code: "en".to_owned(),
            name: "English".to_owned(),
            is_builtin: true,
        },
        LanguageOption {
            code: "de".to_owned(),
            name: "Deutsch".to_owned(),
            is_builtin: true,
        },
        LanguageOption {
            code: "ja".to_owned(),
            name: "日本語".to_owned(),
            is_builtin: true,
        },
    ];
    for entry in external_index() {
        if is_builtin_code(&entry.code) {
            continue;
        }
        list.push(LanguageOption {
            code: entry.code,
            name: entry.name,
            is_builtin: false,
        });
    }
    list
}

/// Clears the cached external pack index and active pack, then notifies observers.
pub fn reload_external_languages() {
    if let Ok(mut guard) = EXTERNAL_INDEX.write() {
        *guard = None;
    }
    if let Ok(mut guard) = ACTIVE_PACK.write() {
        *guard = None;
    }
    let code = current_selection();
    touch_reactive_language(code);
}

/// Ensures `<config_dir>/languages` exists and opens it in the user's default
/// file manager (supporting third-party file managers on Windows via `ShellExecuteW`).
pub fn open_languages_dir() -> Result<(), String> {
    let dir = mioclip_runtime::settings::languages_dir()
        .ok_or_else(|| "cannot locate configuration directory".to_owned())?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    crate::backend::backup::open_dir_in_default_manager(dir)
}

fn clean_zh_cn_template() -> Result<String, String> {
    let mut doc: Value = serde_json::from_str(ZH_CN_JSON).map_err(|e| e.to_string())?;
    if let Some(obj) = doc.as_object_mut() {
        obj.remove("_aliases");
    }
    serde_json::to_string_pretty(&doc)
        .map(|mut s| {
            s.push('\n');
            s
        })
        .map_err(|e| e.to_string())
}

fn export_language_template_to_dir(dir: &Path, locale_code: &str) -> Result<PathBuf, String> {
    let lowered = locale_code.trim().replace('_', "-").to_ascii_lowercase();
    let (filename, owned_json): (&str, Option<String>) = match lowered.as_str() {
        "zh-cn" => ("zh-CN.json", Some(clean_zh_cn_template()?)),
        "zh-tw" => ("zh-TW.json", None),
        "de" => ("de.json", None),
        "ja" => ("ja.json", None),
        _ => ("en.json", None),
    };
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let target = dir.join(filename);
    if !target.exists() {
        let content = match owned_json.as_deref() {
            Some(s) => s,
            None => match filename {
                "zh-TW.json" => ZH_TW_JSON,
                "de.json" => DE_JSON,
                "ja.json" => JA_JSON,
                _ => EN_JSON,
            },
        };
        std::fs::write(&target, content).map_err(|e| e.to_string())?;
    }
    Ok(target)
}

/// Exports the active built-in language (or `en.json` for external packs) into
/// `<config_dir>/languages/` without overwriting an existing user file, refreshes
/// the external pack index, and opens the directory in the user's default file manager.
pub fn export_language_template() -> Result<PathBuf, String> {
    let dir = mioclip_runtime::settings::languages_dir()
        .ok_or_else(|| "cannot locate configuration directory".to_owned())?;
    let active = active_locale();
    let target = export_language_template_to_dir(&dir, &active)?;
    reload_external_languages();
    crate::backend::backup::open_dir_in_default_manager(dir)?;
    Ok(target)
}

pub fn t_owned(text: &str) -> SharedString {
    SharedString::from(t(text))
}

pub fn t(text: &str) -> String {
    let active = active_locale();
    if active == "zh-CN" {
        if has_external_pack("zh-CN")
            && let Some(en_key) = zh_to_en().get(text)
            && let Some(pack) = load_pack("zh-CN")
            && let Some(val) = pack.strings.get(en_key.as_str())
        {
            return val.clone();
        }
        return text.to_owned();
    }
    let en = zh_to_en().get(text).map(String::as_str).unwrap_or(text);
    if active == "en" {
        if has_external_pack("en")
            && let Some(pack) = load_pack("en")
            && let Some(val) = pack.strings.get(en)
        {
            return val.clone();
        }
        return en.to_owned();
    }
    if let Some(pack) = load_pack(&active)
        && let Some(val) = pack.strings.get(en)
    {
        return val.clone();
    }
    en.to_owned()
}

pub fn tr(cn: &str, en: &str) -> String {
    let active = active_locale();
    if active == "zh-CN" {
        if has_external_pack("zh-CN")
            && let Some(pack) = load_pack("zh-CN")
            && let Some(val) = pack.strings.get(en)
        {
            return val.clone();
        }
        return cn.to_owned();
    }
    if active == "en" {
        if has_external_pack("en")
            && let Some(pack) = load_pack("en")
            && let Some(val) = pack.strings.get(en)
        {
            return val.clone();
        }
        return en.to_owned();
    }
    if let Some(pack) = load_pack(&active)
        && let Some(val) = pack.strings.get(en)
    {
        return val.clone();
    }
    en.to_owned()
}

pub fn tf(cn: &str, en: &str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = tr(cn, en);
    for (name, value) in args {
        let placeholder = format!("%{{{name}}}");
        if out.contains(&placeholder) {
            out = out.replace(&placeholder, &value.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static TEST_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    fn reset_state_for_test() {
        if let Ok(mut guard) = EXTERNAL_INDEX.write() {
            *guard = Some(Vec::new());
        }
        if let Ok(mut guard) = ACTIVE_PACK.write() {
            *guard = None;
        }
        if let Ok(mut guard) = ACTIVE_SELECTION.write() {
            *guard = "auto".to_owned();
        }
    }

    #[allow(dead_code)]
    struct TestGuard(std::sync::MutexGuard<'static, ()>);

    impl TestGuard {
        fn lock() -> Self {
            let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            reset_state_for_test();
            Self(guard)
        }
    }

    impl Drop for TestGuard {
        fn drop(&mut self) {
            reset_state_for_test();
        }
    }

    #[test]
    fn resolves_system_locales_and_external_prefixes() {
        let externals = vec![ExternalPackEntry {
            code: "fr".to_owned(),
            name: "Français".to_owned(),
            path: PathBuf::from("fr.json"),
            mtime: None,
        }];
        assert_eq!(resolve_locale_tag("de-CH", &externals), "de");
        assert_eq!(resolve_locale_tag("de_DE", &externals), "de");
        assert_eq!(resolve_locale_tag("zh-CN", &externals), "zh-CN");
        assert_eq!(resolve_locale_tag("zh-Hans-CN", &externals), "zh-CN");
        assert_eq!(resolve_locale_tag("zh-TW", &externals), "zh-TW");
        assert_eq!(resolve_locale_tag("zh-HK", &externals), "zh-TW");
        assert_eq!(resolve_locale_tag("zh-MO", &externals), "zh-TW");
        assert_eq!(resolve_locale_tag("zh-Hant-TW", &externals), "zh-TW");
        assert_eq!(resolve_locale_tag("ja-JP", &externals), "ja");
        assert_eq!(resolve_locale_tag("ja", &externals), "ja");
        assert_eq!(resolve_locale_tag("en-US", &externals), "en");
        assert_eq!(resolve_locale_tag("fr-CA", &externals), "fr");
        assert_eq!(resolve_locale_tag("ko-KR", &externals), "en");
    }

    #[test]
    fn lazy_loads_packs_and_releases_previous_pack_on_switch() {
        let _guard = TestGuard::lock();

        set_language_code("zh-CN");
        assert_eq!(t("概览"), "概览");
        assert_eq!(tr("设置", "Settings"), "设置");
        assert!(ACTIVE_PACK.read().unwrap().is_none());

        set_language_code("en");
        assert_eq!(tr("设置", "Settings"), "Settings");
        assert!(ACTIVE_PACK.read().unwrap().is_none());

        set_language_code("de");
        assert!(ACTIVE_PACK.read().unwrap().is_none());
        let _ = tr("设置", "Settings");
        assert_eq!(
            ACTIVE_PACK.read().unwrap().as_ref().map(|(k, _)| k.as_str()),
            Some("de")
        );

        set_language_code("ja");
        assert_eq!(tr("设置", "Settings"), "設定");
        assert_eq!(
            ACTIVE_PACK.read().unwrap().as_ref().map(|(k, _)| k.as_str()),
            Some("ja")
        );

        set_language_code("zh-TW");
        assert_eq!(tr("剪贴板增强", "Clipboard"), "剪貼簿增強");
        assert_eq!(
            ACTIVE_PACK.read().unwrap().as_ref().map(|(k, _)| k.as_str()),
            Some("zh-tw")
        );

        set_language_code("zh-CN");
        assert!(ACTIVE_PACK.read().unwrap().is_none());
    }

    #[test]
    fn parses_meta_and_flat_external_packs_with_english_fallback() {
        let _guard = TestGuard::lock();

        let dir = std::env::temp_dir().join("mioclip-i18n-external-pack-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let meta_path = dir.join("fr.json");
        std::fs::write(
            &meta_path,
            r#"{
                "_meta": { "code": "fr", "name": "Français" },
                "strings": { "Settings": "Paramètres" }
            }"#,
        )
        .unwrap();

        let flat_path = dir.join("es.json");
        std::fs::write(&flat_path, r#"{ "Settings": "Ajustes" }"#).unwrap();

        let scanned = scan_external_dir(&dir);
        assert_eq!(scanned.len(), 2);
        assert!(scanned.iter().any(|e| e.code == "fr" && e.name == "Français"));
        assert!(scanned.iter().any(|e| e.code == "es" && e.name == "es"));

        *EXTERNAL_INDEX.write().unwrap() = Some(scanned);
        set_language_code("fr");
        assert_eq!(tr("设置", "Settings"), "Paramètres");
        assert_eq!(tr("未知", "Untranslated"), "Untranslated");

        set_language_code("es");
        assert_eq!(tr("设置", "Settings"), "Ajustes");
        assert_eq!(tr("未知", "Untranslated"), "Untranslated");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundled_locale_packs_have_full_key_and_placeholder_parity() {
        let zh: Value = serde_json::from_str(ZH_CN_JSON).expect("valid zh-CN.json");
        let zh_tw: Value = serde_json::from_str(ZH_TW_JSON).expect("valid zh-TW.json");
        let en: Value = serde_json::from_str(EN_JSON).expect("valid en.json");
        let de: Value = serde_json::from_str(DE_JSON).expect("valid de.json");
        let ja: Value = serde_json::from_str(JA_JSON).expect("valid ja.json");

        let zh_strings = zh["strings"].as_object().expect("zh-CN strings");
        let zh_tw_strings = zh_tw["strings"].as_object().expect("zh-TW strings");
        let en_strings = en["strings"].as_object().expect("en strings");
        let de_strings = de["strings"].as_object().expect("de strings");
        let ja_strings = ja["strings"].as_object().expect("ja strings");

        assert_eq!(zh_strings.len(), en_strings.len());
        assert_eq!(zh_tw_strings.len(), en_strings.len());
        assert_eq!(de_strings.len(), en_strings.len());
        assert_eq!(ja_strings.len(), en_strings.len());

        for key in en_strings.keys() {
            assert!(zh_strings.contains_key(key), "zh-CN.json missing key: {key:?}");
            assert!(
                zh_tw_strings.contains_key(key),
                "zh-TW.json missing key: {key:?}"
            );
            assert!(de_strings.contains_key(key), "de.json missing key: {key:?}");
            assert!(ja_strings.contains_key(key), "ja.json missing key: {key:?}");
        }
        if let Some(aliases) = zh.get("_aliases").and_then(Value::as_object) {
            for (alias, target) in aliases {
                let target_key = target.as_str().expect("alias target string");
                assert!(
                    en_strings.contains_key(target_key),
                    "zh-CN.json alias {alias:?} points to missing key {target_key:?}"
                );
            }
        }
    }

    #[test]
    fn exports_language_template_without_overwriting_existing() {
        let dir = std::env::temp_dir().join("mioclip-i18n-export-template-test");
        let _ = std::fs::remove_dir_all(&dir);

        let de_path = export_language_template_to_dir(&dir, "de").expect("export de template");
        assert_eq!(de_path.file_name().and_then(|n| n.to_str()), Some("de.json"));
        let de_raw = std::fs::read_to_string(&de_path).expect("read exported de.json");
        let de_val: Value = serde_json::from_str(&de_raw).expect("valid exported de.json");
        assert_eq!(de_val["_meta"]["code"], "de");

        // Never overwrite an existing user file.
        std::fs::write(&de_path, r#"{"Settings":"Eigene"}"#).expect("write user override");
        let de_again = export_language_template_to_dir(&dir, "de").expect("re-export de");
        assert_eq!(de_again, de_path);
        assert_eq!(
            std::fs::read_to_string(&de_path).expect("read preserved"),
            r#"{"Settings":"Eigene"}"#
        );

        // zh-CN export omits internal `_aliases`.
        let zh_path = export_language_template_to_dir(&dir, "zh-CN").expect("export zh-CN");
        let zh_raw = std::fs::read_to_string(&zh_path).expect("read exported zh-CN.json");
        let zh_val: Value = serde_json::from_str(&zh_raw).expect("valid exported zh-CN.json");
        assert_eq!(zh_val["_meta"]["code"], "zh-CN");
        assert!(zh_val.get("_aliases").is_none());

        // External / unknown codes fall back to en.json.
        let en_path = export_language_template_to_dir(&dir, "fr").expect("export fallback en");
        assert_eq!(en_path.file_name().and_then(|n| n.to_str()), Some("en.json"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn switching_de_back_to_auto_resolves_synchronously_to_system_language() {
        let _guard = TestGuard::lock();

        set_language_code("de");
        assert_eq!(active_locale(), "de");
        assert_eq!(tr("常规", "General"), "Allgemein");

        set_language_code("auto");
        let expected = resolve_locale_tag(&mioclip_core::system_language(), &[]);
        assert_eq!(active_locale(), expected);
        assert_ne!(
            tr("常规", "General"),
            "Allgemein",
            "stale German must not leak after switching back to auto"
        );
    }

    #[test]
    fn english_helper_treats_zh_tw_as_chinese() {
        let _guard = TestGuard::lock();

        set_language_code("zh-CN");
        assert!(!english());
        set_language_code("zh-TW");
        assert!(!english());
        set_language_code("en");
        assert!(english());
        set_language_code("de");
        assert!(english());
        set_language_code("ja");
        assert!(english());
    }

    #[test]
    fn tf_replaces_placeholders() {
        let _guard = TestGuard::lock();

        set_language_code("zh-CN");
        assert_eq!(
            tf("共 %{count} 个 %{kind}", "%{count} %{kind} total", &[("count", &3), ("kind", &"扩展")]),
            "共 3 个 扩展"
        );
        set_language_code("en");
        assert_eq!(
            tf("共 %{count} 个 %{kind}", "%{count} %{kind} total", &[("count", &3), ("kind", &"extensions")]),
            "3 extensions total"
        );
    }
}
