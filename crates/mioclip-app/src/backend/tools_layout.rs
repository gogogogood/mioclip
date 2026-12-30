//! Independent Tools Bar command layout (`tools_order`, `tools_folders`, separators)
//! and submenu payload builder.

use std::collections::{HashMap, HashSet};

use mioclip_ext::registry::ExtensionEntry;
use mioclip_runtime::{
    settings::{ExtensionFolder, Settings, command_hotkey_key, parse_command_hotkey_key},
    types::{LiveAction, LiveButton, entry_id},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{model::ToolsBarPayload, types::ToolsLayoutItem};

pub const TOOLS_FOLDER_PREFIX: &str = "mioclip.tools.folder.";
pub const TOOLS_SEPARATOR_PREFIX: &str = "mioclip.tools.separator.";
pub const MAX_TOOLS_FOLDER_DEPTH: usize = 3;

pub fn is_tools_folder(id: &str) -> bool {
    id.starts_with(TOOLS_FOLDER_PREFIX)
}

pub fn is_tools_separator(id: &str) -> bool {
    id.starts_with(TOOLS_SEPARATOR_PREFIX)
}

fn unique_id(prefix: &str, existing: &HashSet<String>) -> String {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut seq = 0u64;
    loop {
        let candidate = if seq == 0 {
            format!("{prefix}{ts}")
        } else {
            format!("{prefix}{ts}.{seq}")
        };
        if !existing.contains(&candidate) {
            return candidate;
        }
        seq += 1;
    }
}

fn all_known_layout_ids(prefs: &Settings) -> HashSet<String> {
    let mut set = HashSet::new();
    for id in &prefs.tools_order {
        set.insert(id.clone());
    }
    for f in &prefs.tools_folders {
        set.insert(f.id.clone());
        for cid in &f.items {
            set.insert(cid.clone());
        }
    }
    set
}

fn collect_live_commands(
    entries: &[ExtensionEntry],
    prefs: &Settings,
) -> (Vec<String>, HashMap<String, ToolsLayoutItem>) {
    let mut ordered_ext_ids: Vec<String> = Vec::new();
    let mut seen_ext = HashSet::new();
    for id in &prefs.extension_order {
        if seen_ext.insert(id.clone()) {
            ordered_ext_ids.push(id.clone());
        }
    }
    for entry in entries {
        let id = entry_id(entry);
        if seen_ext.insert(id.clone()) {
            ordered_ext_ids.push(id);
        }
    }

    let mut ordered_cmd_ids = Vec::new();
    let mut map = HashMap::new();
    for ext_id in ordered_ext_ids {
        let Some(entry) = entries
            .iter()
            .find(|e| e.is_enabled() && entry_id(e) == ext_id)
        else {
            continue;
        };
        let Some(ext) = entry.extension.as_ref() else {
            continue;
        };
        if ext.commands.is_empty() {
            continue;
        }
        let ext_icon = prefs
            .extension_icons
            .get(&ext_id)
            .cloned()
            .or_else(|| ext.icon.clone());
        let single_cmd = ext.commands.len() == 1;
        for cmd in &ext.commands {
            let key = command_hotkey_key(&ext_id, &cmd.id);
            let hotkey = prefs.command_hotkeys.get(&key).cloned();
            let default_icon = cmd.icon.clone().or_else(|| ext_icon.clone());
            let custom_icon = prefs.command_icons.get(&key).cloned();
            let icon = custom_icon.clone().or_else(|| default_icon.clone());
            let title = if single_cmd {
                ext.name.clone()
            } else {
                cmd.title.clone()
            };
            let item = ToolsLayoutItem {
                id: key.clone(),
                title,
                extension_id: ext_id.clone(),
                extension_name: ext.name.clone(),
                command_id: cmd.id.clone(),
                mode: match cmd.mode {
                    mioclip_ext::CommandMode::Silent => "silent",
                    mioclip_ext::CommandMode::Panel => "panel",
                }
                .to_owned(),
                icon,
                custom_icon,
                default_icon,
                hotkey,
                enabled: prefs.is_command_enabled(&ext_id, &cmd.id, cmd.default_enabled),
                folder: false,
                separator: false,
                folder_items: Vec::new(),
                parent_folder: None,
            };
            ordered_cmd_ids.push(key.clone());
            map.insert(key, item);
        }
    }
    (ordered_cmd_ids, map)
}

fn separator_item(id: String, parent_folder: Option<String>) -> ToolsLayoutItem {
    ToolsLayoutItem {
        id,
        title: String::new(),
        extension_id: String::new(),
        extension_name: String::new(),
        command_id: String::new(),
        mode: String::new(),
        icon: None,
        custom_icon: None,
        default_icon: None,
        hotkey: None,
        enabled: true,
        folder: false,
        separator: true,
        folder_items: Vec::new(),
        parent_folder,
    }
}

/// Builds the ordered list of Tools Bar layout items (folders, separators, and live
/// commands from enabled extensions). Unplaced commands append flat at top level
/// (Option A) in `extension_order` / `entries` order.
pub fn describe_tools_items(entries: &[ExtensionEntry], prefs: &Settings) -> Vec<ToolsLayoutItem> {
    let (live_cmd_order, live_cmds) = collect_live_commands(entries, prefs);
    let folder_by_id: HashMap<&str, &ExtensionFolder> = prefs
        .tools_folders
        .iter()
        .map(|f| (f.id.as_str(), f))
        .collect();

    let mut parent_of: HashMap<String, String> = HashMap::new();
    for folder in &prefs.tools_folders {
        for cid in &folder.items {
            parent_of
                .entry(cid.clone())
                .or_insert_with(|| folder.id.clone());
        }
    }

    let valid_child = |id: &str| -> bool {
        live_cmds.contains_key(id) || folder_by_id.contains_key(id) || is_tools_separator(id)
    };

    let mut out = Vec::new();
    let mut emitted_top = HashSet::new();

    // 1. Explicit top-level order from `prefs.tools_order`.
    for id in &prefs.tools_order {
        if parent_of.contains_key(id) || !emitted_top.insert(id.clone()) {
            continue;
        }
        if let Some(cmd) = live_cmds.get(id) {
            out.push(cmd.clone());
        } else if let Some(folder) = folder_by_id.get(id.as_str()) {
            out.push(ToolsLayoutItem {
                id: folder.id.clone(),
                title: folder.name.clone(),
                extension_id: String::new(),
                extension_name: String::new(),
                command_id: String::new(),
                mode: String::new(),
                icon: folder
                    .icon
                    .clone()
                    .or_else(|| Some("labeled:folder".to_owned())),
                custom_icon: folder.icon.clone(),
                default_icon: Some("labeled:folder".to_owned()),
                hotkey: None,
                enabled: true,
                folder: true,
                separator: false,
                folder_items: folder
                    .items
                    .iter()
                    .filter(|cid| valid_child(cid))
                    .cloned()
                    .collect(),
                parent_folder: None,
            });
        } else if is_tools_separator(id) {
            out.push(separator_item(id.clone(), None));
        }
    }

    // 2. Any top-level folders not listed in `tools_order`.
    for folder in &prefs.tools_folders {
        if parent_of.contains_key(&folder.id) || !emitted_top.insert(folder.id.clone()) {
            continue;
        }
        out.push(ToolsLayoutItem {
            id: folder.id.clone(),
            title: folder.name.clone(),
            extension_id: String::new(),
            extension_name: String::new(),
            command_id: String::new(),
            mode: String::new(),
            icon: folder
                .icon
                .clone()
                .or_else(|| Some("labeled:folder".to_owned())),
            custom_icon: folder.icon.clone(),
            default_icon: Some("labeled:folder".to_owned()),
            hotkey: None,
            enabled: true,
            folder: true,
            separator: false,
            folder_items: folder
                .items
                .iter()
                .filter(|cid| valid_child(cid))
                .cloned()
                .collect(),
            parent_folder: None,
        });
    }

    // 3. Append any enabled commands not yet placed in `tools_order` or any folder flat (Option A).
    for cmd_id in live_cmd_order {
        if parent_of.contains_key(&cmd_id) || !emitted_top.insert(cmd_id.clone()) {
            continue;
        }
        if let Some(cmd) = live_cmds.get(&cmd_id) {
            out.push(cmd.clone());
        }
    }

    // 4. Include nested folders and nested separators/commands so UI tree lookup finds every child.
    let mut emitted_all: HashSet<String> = out.iter().map(|i| i.id.clone()).collect();
    for folder in &prefs.tools_folders {
        if emitted_all.insert(folder.id.clone()) {
            out.push(ToolsLayoutItem {
                id: folder.id.clone(),
                title: folder.name.clone(),
                extension_id: String::new(),
                extension_name: String::new(),
                command_id: String::new(),
                mode: String::new(),
                icon: folder
                    .icon
                    .clone()
                    .or_else(|| Some("labeled:folder".to_owned())),
                custom_icon: folder.icon.clone(),
                default_icon: Some("labeled:folder".to_owned()),
                hotkey: None,
                enabled: true,
                folder: true,
                separator: false,
                folder_items: folder
                    .items
                    .iter()
                    .filter(|cid| valid_child(cid))
                    .cloned()
                    .collect(),
                parent_folder: parent_of.get(&folder.id).cloned(),
            });
        }
        for cid in &folder.items {
            if !emitted_all.insert(cid.clone()) {
                continue;
            }
            if let Some(cmd) = live_cmds.get(cid) {
                let mut child = cmd.clone();
                child.parent_folder = Some(folder.id.clone());
                out.push(child);
            } else if is_tools_separator(cid) {
                out.push(separator_item(cid.clone(), Some(folder.id.clone())));
            }
        }
    }

    out
}

fn make_button(target: LiveAction) -> LiveButton {
    LiveButton {
        target,
        text: String::new(),
        full_text: String::new(),
        html: None,
        process: String::new(),
        deferred: None,
        can_paste: false,
        can_cut: false,
    }
}

fn populate_dynamic_command_items(
    entries: &[ExtensionEntry],
    prefs: &Settings,
    ext_id: &str,
    command_id: &str,
) -> Vec<mioclip_exec::module_rt::DynamicCommandItem> {
    let Some(entry) = entries
        .iter()
        .find(|e| e.is_enabled() && entry_id(e) == ext_id)
    else {
        return Vec::new();
    };
    let Some(ext) = entry.extension.as_ref() else {
        return Vec::new();
    };
    let Some(script_source) = super::find_module_script_source(&ext.actions) else {
        return Vec::new();
    };
    let stored = prefs.merged_extension_options_for(ext_id);
    let resolved = mioclip_runtime::catalog::resolve_extension_options(ext, stored.as_ref());
    let boolean_options = mioclip_runtime::catalog::resolve_boolean_options(ext);
    let number_options = mioclip_runtime::catalog::resolve_number_options(ext);
    let secret_options = mioclip_runtime::catalog::resolve_secret_options(ext);
    let mut safe_options = (*resolved).clone();
    for secret_key in secret_options.iter() {
        safe_options.remove(secret_key);
    }
    let inv = mioclip_exec::Invocation {
        full_text: "",
        matched: "",
        html: None,
        markdown: None,
        options: &safe_options,
        boolean_options: Some(&boolean_options),
        number_options: Some(&number_options),
        item: None,
        modifiers: mioclip_ext::keycombo::Modifiers::default(),
        can_paste: false,
        can_cut: false,
        app_name: "",
        process: "",
        copy_shortcut: mioclip_core::manifest::CopyShortcut::default(),
        paste_shortcut: mioclip_core::manifest::PasteShortcut::default(),
        paste_settle_ms: None,
    };
    let base_dir = (!entry.path.as_os_str().is_empty()).then(|| entry.path.clone());
    let res = mioclip_exec::with_extension_scope_full(
        mioclip_runtime::settings::storage_dir(),
        mioclip_runtime::settings::sync_storage_dir(),
        None,
        mioclip_runtime::settings::extension_data_dir(),
        ext_id.to_owned(),
        || {
            mioclip_exec::module_rt::populate_module_command(
                &script_source,
                base_dir.as_deref(),
                command_id,
                &inv,
                200,
            )
        },
    );
    match res {
        Ok(items) => items,
        Err(e) => {
            tracing::warn!(
                diag_logged = true,
                ext = %ext_id,
                cmd = %command_id,
                error = %e,
                "populateCommand failed"
            );
            mioclip_core::diag_log::warn(
                &format!("ext:{ext_id}"),
                &format!("populateCommand({command_id}) failed: {e}"),
            );
            Vec::new()
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolsMenuEntry {
    id: u32,
    title: String,
    icon: Option<String>,
    separator: bool,
    deferred_wait: bool,
    primary_action: bool,
    children: Vec<ToolsMenuEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolsBarLabel {
    title: String,
    icon: Option<String>,
    separator: bool,
    deferred_wait: bool,
    has_submenu: bool,
    primary_action: bool,
    submenu: Vec<ToolsMenuEntry>,
}

/// Normalizes a JS `DynamicCommandItem` `(icon, show_title)` pair into the single
/// internal `"labeled:"` icon representation while keeping pure-text specs intact.
fn normalize_dynamic_icon(icon: Option<&str>, fallback: &str, show_title: bool) -> Option<String> {
    let raw = icon
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback);
    let (inner_opt, already_labeled) = crate::ui::action_bar::split_labeled_icon(Some(raw));
    let inner = inner_opt?;
    let is_text = inner.eq_ignore_ascii_case("text")
        || inner.eq_ignore_ascii_case("none")
        || inner
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("text:"));
    if is_text {
        Some(inner.to_owned())
    } else {
        Some(crate::ui::action_bar::format_labeled_icon(
            inner,
            show_title || already_labeled,
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn append_dynamic_command_entries(
    items: &[mioclip_exec::module_rt::DynamicCommandItem],
    ext_id: &str,
    cmd_id: &str,
    top_count: usize,
    root_idx: usize,
    extra_buttons: &mut Vec<LiveButton>,
    extra_roots: &mut Vec<usize>,
) -> Vec<ToolsMenuEntry> {
    let mut out = Vec::with_capacity(items.len());
    let mut pending_sep = false;
    for item in items {
        if item.separator && item.id.is_empty() && item.children.is_empty() {
            if !out.is_empty() {
                pending_sep = true;
            }
            continue;
        }
        if !item.children.is_empty() {
            let children = append_dynamic_command_entries(
                &item.children,
                ext_id,
                cmd_id,
                top_count,
                root_idx,
                extra_buttons,
                extra_roots,
            );
            if children.is_empty() {
                continue;
            }
            let sep = pending_sep || (!out.is_empty() && item.separator);
            pending_sep = false;
            out.push(ToolsMenuEntry {
                id: 0,
                title: item.title.clone(),
                icon: normalize_dynamic_icon(
                    item.icon.as_deref(),
                    "labeled:folder",
                    item.show_title,
                ),
                separator: sep,
                deferred_wait: false,
                primary_action: false,
                children,
            });
            continue;
        }
        if item.id.is_empty() {
            continue;
        }
        let sep = pending_sep || (!out.is_empty() && item.separator);
        pending_sep = false;
        let id = (top_count + extra_buttons.len()) as u32;
        extra_buttons.push(make_button(LiveAction::ExtensionCommand {
            extension_id: ext_id.to_owned(),
            command_id: cmd_id.to_owned(),
            item_id: Some(item.id.clone()),
        }));
        extra_roots.push(root_idx);
        out.push(ToolsMenuEntry {
            id,
            title: item.title.clone(),
            icon: normalize_dynamic_icon(item.icon.as_deref(), "zap", item.show_title),
            separator: sep,
            deferred_wait: false,
            primary_action: false,
            children: Vec::new(),
        });
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn build_submenu_entries(
    entries_src: &[ExtensionEntry],
    prefs: &Settings,
    child_ids: &[String],
    by_id: &HashMap<&str, &ToolsLayoutItem>,
    top_count: usize,
    root_idx: usize,
    extra_buttons: &mut Vec<LiveButton>,
    extra_roots: &mut Vec<usize>,
    visiting: &mut HashSet<String>,
) -> Vec<ToolsMenuEntry> {
    let mut entries = Vec::new();
    let mut pending_sep = false;

    for cid in child_ids {
        let Some(item) = by_id.get(cid.as_str()) else {
            continue;
        };
        if item.separator {
            if !entries.is_empty() {
                pending_sep = true;
            }
            continue;
        }
        if item.folder {
            if !visiting.insert(item.id.clone()) {
                continue;
            }
            let children = build_submenu_entries(
                entries_src,
                prefs,
                &item.folder_items,
                by_id,
                top_count,
                root_idx,
                extra_buttons,
                extra_roots,
                visiting,
            );
            visiting.remove(&item.id);
            if children.is_empty() {
                continue;
            }
            let sep = pending_sep;
            pending_sep = false;
            entries.push(ToolsMenuEntry {
                id: 0,
                title: item.title.clone(),
                icon: item
                    .icon
                    .clone()
                    .or_else(|| Some("labeled:folder".to_owned())),
                separator: sep,
                deferred_wait: false,
                primary_action: false,
                children,
            });
            continue;
        }
        if !item.enabled {
            continue;
        }
        let sep = pending_sep;
        pending_sep = false;
        {
            let dyn_items = populate_dynamic_command_items(
                entries_src,
                prefs,
                &item.extension_id,
                &item.command_id,
            );
            if !dyn_items.is_empty() {
                let dyn_children = append_dynamic_command_entries(
                    &dyn_items,
                    &item.extension_id,
                    &item.command_id,
                    top_count,
                    root_idx,
                    extra_buttons,
                    extra_roots,
                );
                if !dyn_children.is_empty() {
                    entries.push(ToolsMenuEntry {
                        id: 0,
                        title: item.title.clone(),
                        icon: item.icon.clone().or_else(|| Some("zap".to_owned())),
                        separator: sep,
                        deferred_wait: false,
                        primary_action: false,
                        children: dyn_children,
                    });
                    continue;
                }
            }
        }
        let id = (top_count + extra_buttons.len()) as u32;
        extra_buttons.push(make_button(LiveAction::ExtensionCommand {
            extension_id: item.extension_id.clone(),
            command_id: item.command_id.clone(),
            item_id: None,
        }));
        extra_roots.push(root_idx);
        entries.push(ToolsMenuEntry {
            id,
            title: item.title.clone(),
            icon: item.icon.clone().or_else(|| Some("zap".to_owned())),
            separator: sep,
            deferred_wait: false,
            primary_action: false,
            children: Vec::new(),
        });
    }

    entries
}

/// Returns `true` when at least one enabled extension exposes an enabled tools command.
pub fn has_enabled_tools_commands(entries: &[ExtensionEntry], prefs: &Settings) -> bool {
    entries.iter().any(|entry| {
        if !entry.is_enabled() {
            return false;
        }
        let Some(ext) = entry.extension.as_ref() else {
            return false;
        };
        if ext.commands.is_empty() {
            return false;
        }
        let ext_id = entry_id(entry);
        ext.commands
            .iter()
            .any(|cmd| prefs.is_command_enabled(&ext_id, &cmd.id, cmd.default_enabled))
    })
}

/// Builds the Tools Bar overlay payload directly from `describe_tools_items`,
/// honoring custom ordering, folders (submenus), separators, and `disabled_commands`.
pub fn build_tools_bar_payload(
    entries: &[ExtensionEntry],
    prefs: &Settings,
    _x: f64,
    y: f64,
    work_area: Option<[f32; 4]>,
) -> Option<ToolsBarPayload> {
    let items = describe_tools_items(entries, prefs);
    let by_id: HashMap<&str, &ToolsLayoutItem> = items.iter().map(|i| (i.id.as_str(), i)).collect();

    enum TopNode {
        Command {
            title: String,
            icon: Option<String>,
            extension_id: String,
            command_id: String,
        },
        Folder {
            title: String,
            icon: Option<String>,
            children: Vec<String>,
        },
        Separator,
    }

    let mut raw_top: Vec<TopNode> = Vec::new();
    let mut has_command = false;

    for item in &items {
        if item.parent_folder.is_some() {
            continue;
        }
        if item.separator {
            raw_top.push(TopNode::Separator);
        } else if item.folder {
            raw_top.push(TopNode::Folder {
                title: item.title.clone(),
                icon: item.icon.clone(),
                children: item.folder_items.clone(),
            });
        } else if item.enabled {
            has_command = true;
            raw_top.push(TopNode::Command {
                title: item.title.clone(),
                icon: item.icon.clone(),
                extension_id: item.extension_id.clone(),
                command_id: item.command_id.clone(),
            });
        }
    }

    if !has_command && !raw_top.iter().any(|n| matches!(n, TopNode::Folder { .. })) {
        return None;
    }

    // Reserve top-level slots lazily after filtering empty folders & deduping separators.
    let mut filtered_top: Vec<(TopNode, bool, Vec<ToolsMenuEntry>)> = Vec::new();
    let mut extra_buttons: Vec<LiveButton> = Vec::new();
    let mut extra_roots: Vec<usize> = Vec::new();
    let mut pending_sep = false;

    for node in raw_top {
        match node {
            TopNode::Separator => {
                if !filtered_top.is_empty() {
                    pending_sep = true;
                }
            }
            TopNode::Command {
                ref extension_id,
                ref command_id,
                ..
            } => {
                let root_idx = filtered_top.len();
                let dyn_items =
                    populate_dynamic_command_items(entries, prefs, extension_id, command_id);
                let submenu = if dyn_items.is_empty() {
                    Vec::new()
                } else {
                    append_dynamic_command_entries(
                        &dyn_items,
                        extension_id,
                        command_id,
                        0,
                        root_idx,
                        &mut extra_buttons,
                        &mut extra_roots,
                    )
                };
                let sep = pending_sep;
                pending_sep = false;
                filtered_top.push((node, sep, submenu));
            }
            TopNode::Folder {
                ref title,
                ref icon,
                ref children,
            } => {
                let before_len = extra_buttons.len();
                let root_idx = filtered_top.len();
                let mut visiting = HashSet::new();
                let sub = build_submenu_entries(
                    entries,
                    prefs,
                    children,
                    &by_id,
                    0,
                    root_idx,
                    &mut extra_buttons,
                    &mut extra_roots,
                    &mut visiting,
                );
                if sub.is_empty() {
                    extra_buttons.truncate(before_len);
                    extra_roots.truncate(before_len);
                    continue;
                }
                let sep = pending_sep;
                pending_sep = false;
                filtered_top.push((
                    TopNode::Folder {
                        title: title.clone(),
                        icon: icon.clone(),
                        children: Vec::new(),
                    },
                    sep,
                    sub,
                ));
            }
        }
    }

    let top_count = filtered_top.len();
    if filtered_top.is_empty() {
        return None;
    }

    fn shift_submenu_ids(entries: &mut [ToolsMenuEntry], offset: u32) {
        for e in entries {
            if e.children.is_empty() {
                e.id += offset;
            } else {
                shift_submenu_ids(&mut e.children, offset);
            }
        }
    }

    let mut top_buttons = Vec::with_capacity(top_count);
    let mut labels: Vec<Value> = Vec::with_capacity(top_count);
    for (node, sep_before, mut submenu) in filtered_top {
        match node {
            TopNode::Separator => {}
            TopNode::Command {
                title,
                icon,
                extension_id,
                command_id,
                ..
            } => {
                let has_submenu = !submenu.is_empty();
                if has_submenu {
                    shift_submenu_ids(&mut submenu, top_count as u32);
                }
                top_buttons.push(make_button(LiveAction::ExtensionCommand {
                    extension_id,
                    command_id,
                    item_id: None,
                }));
                let lbl = ToolsBarLabel {
                    title,
                    icon: icon.or_else(|| Some("zap".to_owned())),
                    separator: sep_before,
                    deferred_wait: false,
                    has_submenu,
                    primary_action: false,
                    submenu,
                };
                if let Ok(v) = serde_json::to_value(lbl) {
                    labels.push(v);
                }
            }
            TopNode::Folder { title, icon, .. } => {
                shift_submenu_ids(&mut submenu, top_count as u32);
                top_buttons.push(make_button(LiveAction::ExtensionCommandGroup));
                let lbl = ToolsBarLabel {
                    title,
                    icon: icon.or_else(|| Some("labeled:folder".to_owned())),
                    separator: sep_before,
                    deferred_wait: false,
                    has_submenu: true,
                    primary_action: false,
                    submenu,
                };
                if let Ok(v) = serde_json::to_value(lbl) {
                    labels.push(v);
                }
            }
        }
    }

    let mut button_roots: Vec<usize> = (0..top_count).collect();
    button_roots.extend(extra_roots);
    top_buttons.extend(extra_buttons);

    let place = if work_area.is_some_and(|[_, _, _, wb]| y + 80.0 > f64::from(wb)) {
        "above"
    } else {
        "below"
    };
    Some((top_buttons, button_roots, labels, place))
}

fn ensure_top_order_seeded(entries: &[ExtensionEntry], prefs: &mut Settings) {
    let in_folder: HashSet<String> = prefs
        .tools_folders
        .iter()
        .flat_map(|f| f.items.iter().cloned())
        .collect();
    let mut top = Vec::new();
    let mut seen = HashSet::new();
    for id in &prefs.tools_order {
        if !in_folder.contains(id) && seen.insert(id.clone()) {
            top.push(id.clone());
        }
    }
    for item in describe_tools_items(entries, prefs) {
        if item.parent_folder.is_none() && seen.insert(item.id.clone()) {
            top.push(item.id);
        }
    }
    prefs.tools_order = top;
}

fn folder_depth(folders: &[ExtensionFolder], id: &str) -> usize {
    let mut depth = 0usize;
    let mut cur = id;
    let mut seen = HashSet::new();
    while seen.insert(cur.to_owned()) {
        let Some(parent) = folders.iter().find(|f| f.items.iter().any(|c| c == cur)) else {
            break;
        };
        depth += 1;
        cur = parent.id.as_str();
    }
    depth
}

fn subtree_height(folders: &[ExtensionFolder], id: &str) -> usize {
    fn walk(folders: &[ExtensionFolder], id: &str, seen: &mut HashSet<String>) -> usize {
        if !seen.insert(id.to_owned()) {
            return 0;
        }
        let Some(f) = folders.iter().find(|f| f.id == id) else {
            return 0;
        };
        let mut best = 0usize;
        for cid in &f.items {
            if is_tools_folder(cid) {
                best = best.max(1 + walk(folders, cid, seen));
            }
        }
        seen.remove(id);
        best
    }
    let mut seen = HashSet::new();
    walk(folders, id, &mut seen)
}

fn would_create_cycle(folders: &[ExtensionFolder], target_parent: &str, moving_id: &str) -> bool {
    if target_parent == moving_id {
        return true;
    }
    let mut cur = target_parent;
    let mut seen = HashSet::new();
    while seen.insert(cur.to_owned()) {
        let Some(parent) = folders.iter().find(|f| f.items.iter().any(|c| c == cur)) else {
            break;
        };
        if parent.id == moving_id {
            return true;
        }
        cur = parent.id.as_str();
    }
    false
}

fn find_root_ancestor(folders: &[ExtensionFolder], id: &str) -> String {
    let mut cur = id.to_owned();
    let mut seen = HashSet::new();
    while seen.insert(cur.clone()) {
        if let Some(parent) = folders.iter().find(|f| f.items.iter().any(|c| c == &cur)) {
            cur = parent.id.clone();
        } else {
            break;
        }
    }
    cur
}

fn insert_id_after(
    entries: &[ExtensionEntry],
    prefs: &mut Settings,
    new_id: &str,
    after_id: Option<&str>,
    check_folder_depth: bool,
) {
    ensure_top_order_seeded(entries, prefs);
    if let Some(anchor) = after_id.filter(|s| !s.is_empty()) {
        if let Some(parent_idx) = prefs
            .tools_folders
            .iter()
            .position(|f| f.items.iter().any(|c| c == anchor))
        {
            let parent_id = prefs.tools_folders[parent_idx].id.clone();
            let depth_ok = !check_folder_depth
                || folder_depth(&prefs.tools_folders, &parent_id) + 1 < MAX_TOOLS_FOLDER_DEPTH;
            if depth_ok {
                if let Some(pos) = prefs.tools_folders[parent_idx]
                    .items
                    .iter()
                    .position(|c| c == anchor)
                {
                    prefs.tools_folders[parent_idx]
                        .items
                        .insert(pos + 1, new_id.to_owned());
                    return;
                }
            } else {
                let root_id = find_root_ancestor(&prefs.tools_folders, &parent_id);
                if let Some(pos) = prefs.tools_order.iter().position(|x| x == &root_id) {
                    prefs.tools_order.insert(pos + 1, new_id.to_owned());
                } else {
                    prefs.tools_order.insert(0, new_id.to_owned());
                }
                return;
            }
        } else if let Some(pos) = prefs.tools_order.iter().position(|x| x == anchor) {
            prefs.tools_order.insert(pos + 1, new_id.to_owned());
            return;
        }
    }
    prefs.tools_order.insert(0, new_id.to_owned());
}

pub fn create_folder(
    entries: &[ExtensionEntry],
    prefs: &mut Settings,
    default_name: &str,
    after: Option<&str>,
    parent: Option<&str>,
) -> Result<String, String> {
    ensure_top_order_seeded(entries, prefs);
    let existing = all_known_layout_ids(prefs);
    let fid = unique_id(TOOLS_FOLDER_PREFIX, &existing);

    if let Some(pid) = parent.filter(|s| !s.is_empty()) {
        if !prefs.tools_folders.iter().any(|f| f.id == pid) {
            return Err("找不到目标文件夹".into());
        }
        if folder_depth(&prefs.tools_folders, pid) + 1 >= MAX_TOOLS_FOLDER_DEPTH {
            return Err("工具栏文件夹最多支持 3 层嵌套".into());
        }
    }

    prefs.tools_folders.push(ExtensionFolder {
        id: fid.clone(),
        name: default_name.to_owned(),
        items: Vec::new(),
        icon: None,
    });

    if let Some(pid) = parent.filter(|s| !s.is_empty()) {
        if let Some(p) = prefs.tools_folders.iter_mut().find(|f| f.id == pid) {
            p.items.push(fid.clone());
        }
    } else {
        insert_id_after(entries, prefs, &fid, after, true);
    }
    Ok(fid)
}

pub fn create_separator(
    entries: &[ExtensionEntry],
    prefs: &mut Settings,
    after: Option<&str>,
) -> Result<String, String> {
    let existing = all_known_layout_ids(prefs);
    let sid = unique_id(TOOLS_SEPARATOR_PREFIX, &existing);
    insert_id_after(entries, prefs, &sid, after, false);
    Ok(sid)
}

pub fn rename_folder(prefs: &mut Settings, payload: &str) -> Result<(), String> {
    let (id, raw_name): (String, String) =
        serde_json::from_str(payload).map_err(|_| "文件夹名称格式无效")?;
    let name = raw_name.trim();
    if name.is_empty() {
        return Err("文件夹名称不能为空".into());
    }
    let folder = prefs
        .tools_folders
        .iter_mut()
        .find(|f| f.id == id)
        .ok_or("找不到文件夹")?;
    folder.name = name.to_owned();
    Ok(())
}

pub fn delete_item(prefs: &mut Settings, id: &str) -> Result<(), String> {
    let id = id.trim();
    if is_tools_separator(id) {
        prefs.tools_order.retain(|x| x != id);
        for f in &mut prefs.tools_folders {
            f.items.retain(|x| x != id);
        }
        return Ok(());
    }
    let idx = prefs
        .tools_folders
        .iter()
        .position(|f| f.id == id)
        .ok_or("找不到文件夹")?;
    let removed = prefs.tools_folders.remove(idx);

    let mut promoted_to_parent = false;
    for parent in &mut prefs.tools_folders {
        if let Some(pos) = parent.items.iter().position(|c| c == id) {
            parent.items.remove(pos);
            for (offset, child) in removed.items.iter().enumerate() {
                parent.items.insert(pos + offset, child.clone());
            }
            promoted_to_parent = true;
            break;
        }
    }
    if !promoted_to_parent {
        if let Some(pos) = prefs.tools_order.iter().position(|x| x == id) {
            prefs.tools_order.remove(pos);
            for (offset, child) in removed.items.iter().enumerate() {
                prefs.tools_order.insert(pos + offset, child.clone());
            }
        } else {
            prefs.tools_order.extend(removed.items);
        }
    }
    Ok(())
}

pub fn set_folder_icon(prefs: &mut Settings, folder_id: &str, icon: &str) -> Result<(), String> {
    let folder = prefs
        .tools_folders
        .iter_mut()
        .find(|f| f.id == folder_id)
        .ok_or("找不到文件夹")?;
    let trimmed = icon.trim();
    if trimmed.is_empty() || trimmed == "labeled:folder" {
        folder.icon = None;
        return Ok(());
    }
    super::extensions::validate_icon_value(trimmed)?;
    folder.icon = Some(trimmed.to_owned());
    Ok(())
}

pub fn set_command_icon(
    entries: &[ExtensionEntry],
    prefs: &mut Settings,
    key: &str,
    icon: &str,
) -> Result<(), String> {
    let (ext_id, cmd_id) = parse_command_hotkey_key(key).ok_or("找不到命令")?;
    let exists = entries.iter().any(|e| {
        entry_id(e) == ext_id
            && e.extension
                .as_ref()
                .is_some_and(|ext| ext.commands.iter().any(|c| c.id == cmd_id))
    });
    if !exists {
        return Err("找不到命令".into());
    }
    let trimmed = icon.trim();
    if trimmed.is_empty() {
        prefs.command_icons.remove(key);
        return Ok(());
    }
    super::extensions::validate_icon_value(trimmed)?;
    prefs
        .command_icons
        .insert(key.to_owned(), trimmed.to_owned());
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolsTreeMoveRequest {
    id: String,
    #[serde(default)]
    target_parent: Option<String>,
    target_index: usize,
}

pub fn tree_move(
    entries: &[ExtensionEntry],
    prefs: &mut Settings,
    payload: &str,
) -> Result<(), String> {
    let req: ToolsTreeMoveRequest =
        serde_json::from_str(payload).map_err(|_| "移动参数格式无效")?;
    ensure_top_order_seeded(entries, prefs);

    let known = describe_tools_items(entries, prefs)
        .iter()
        .any(|item| item.id == req.id)
        || prefs.tools_folders.iter().any(|f| f.id == req.id)
        || (is_tools_separator(&req.id) && all_known_layout_ids(prefs).contains(&req.id));
    if !known {
        return Err("找不到要移动的工具项".into());
    }

    let target_parent = req.target_parent.filter(|s| !s.is_empty());
    if let Some(pid) = target_parent.as_deref() {
        if !prefs.tools_folders.iter().any(|f| f.id == pid) {
            return Err("找不到目标文件夹".into());
        }
        if is_tools_folder(&req.id) {
            if would_create_cycle(&prefs.tools_folders, pid, &req.id) {
                return Err("不能将文件夹移入自身或子文件夹".into());
            }
            let target_depth = folder_depth(&prefs.tools_folders, pid);
            let sub_h = subtree_height(&prefs.tools_folders, &req.id);
            if target_depth + 1 + sub_h >= MAX_TOOLS_FOLDER_DEPTH {
                return Err("工具栏文件夹最多支持 3 层嵌套".into());
            }
        }
    }

    // Remove from current location.
    prefs.tools_order.retain(|x| x != &req.id);
    for folder in &mut prefs.tools_folders {
        folder.items.retain(|x| x != &req.id);
    }

    if let Some(pid) = target_parent {
        if let Some(folder) = prefs.tools_folders.iter_mut().find(|f| f.id == pid) {
            let idx = req.target_index.min(folder.items.len());
            folder.items.insert(idx, req.id);
        }
    } else {
        let idx = req.target_index.min(prefs.tools_order.len());
        prefs.tools_order.insert(idx, req.id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mioclip_ext::{CommandMode, Extension, ExtensionCommand};
    use serde_json::json;

    fn mk_entry(
        id: &str,
        name: &str,
        icon: Option<&str>,
        cmds: Vec<ExtensionCommand>,
    ) -> ExtensionEntry {
        ExtensionEntry {
            path: std::path::PathBuf::from(format!("builtin://{id}")),
            name: name.into(),
            identifier: Some(id.into()),
            state: mioclip_ext::registry::ExtensionState::Enabled,
            action_count: 0,
            warnings: Vec::new(),
            error: None,
            extension: Some(Extension {
                version: None,
                min_mioclip_version: None,
                name: name.into(),
                identifier: Some(id.into()),
                icon: icon.map(str::to_owned),
                description: None,
                platforms: Vec::new(),
                entitlements: Vec::new(),
                provides: Vec::new(),
                events: Vec::new(),
                commands: cmds,
                position_mode: None,
                lock_position_mode: false,
                capture_html: false,
                settings_ui: false,
                options: Vec::new(),
                actions: Vec::new(),
            }),
        }
    }

    #[test]
    fn default_layout_is_flat_and_uses_command_icon_with_extension_fallback() {
        let entries = vec![
            mk_entry(
                "ext.single",
                "Clip",
                Some("clipboard"),
                vec![ExtensionCommand {
                    id: "open".into(),
                    title: "Open Clip".into(),
                    mode: CommandMode::Panel,
                    icon: None,
                    default_enabled: true,
                }],
            ),
            mk_entry(
                "ext.multi",
                "Multi",
                Some("layers"),
                vec![
                    ExtensionCommand {
                        id: "a".into(),
                        title: "Cmd A".into(),
                        mode: CommandMode::Panel,
                        icon: Some("star".into()),
                        default_enabled: true,
                    },
                    ExtensionCommand {
                        id: "b".into(),
                        title: "Cmd B".into(),
                        mode: CommandMode::Silent,
                        icon: None,
                        default_enabled: true,
                    },
                ],
            ),
        ];
        let prefs = Settings::default();
        let items = describe_tools_items(&entries, &prefs);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].id, "ext.single#open");
        assert_eq!(items[0].title, "Clip");
        assert_eq!(items[0].icon.as_deref(), Some("clipboard"));
        assert_eq!(items[1].id, "ext.multi#a");
        assert_eq!(items[1].title, "Cmd A");
        assert_eq!(items[1].icon.as_deref(), Some("star"));
        assert_eq!(items[2].id, "ext.multi#b");
        assert_eq!(items[2].title, "Cmd B");
        assert_eq!(items[2].icon.as_deref(), Some("layers"));

        let (btns, roots, labels, _) = build_tools_bar_payload(
            &entries,
            &prefs,
            100.0,
            100.0,
            Some([0.0, 0.0, 1920.0, 1080.0]),
        )
        .expect("payload");
        assert_eq!(labels.len(), 3);
        assert_eq!(btns.len(), 3);
        assert_eq!(roots, vec![0, 1, 2]);
        assert_eq!(labels[0]["hasSubmenu"], false);
        assert_eq!(labels[1]["icon"], "star");
        assert_eq!(labels[2]["icon"], "layers");
    }

    #[test]
    fn folders_separators_tree_move_and_delete_promote_children() {
        let entries = vec![
            mk_entry(
                "ext.a",
                "A",
                Some("zap"),
                vec![ExtensionCommand {
                    id: "open".into(),
                    title: "Open A".into(),
                    mode: CommandMode::Panel,
                    icon: None,
                    default_enabled: true,
                }],
            ),
            mk_entry(
                "ext.b",
                "B",
                Some("star"),
                vec![ExtensionCommand {
                    id: "open".into(),
                    title: "Open B".into(),
                    mode: CommandMode::Panel,
                    icon: None,
                    default_enabled: true,
                }],
            ),
        ];
        let mut prefs = Settings::default();
        let fid = create_folder(&entries, &mut prefs, "Group", None, None).unwrap();
        let _sid = create_separator(&entries, &mut prefs, Some(&fid)).unwrap();
        tree_move(
            &entries,
            &mut prefs,
            &json!({ "id": "ext.a#open", "targetParent": fid, "targetIndex": 0 }).to_string(),
        )
        .unwrap();
        tree_move(
            &entries,
            &mut prefs,
            &json!({ "id": "ext.b#open", "targetParent": fid, "targetIndex": 1 }).to_string(),
        )
        .unwrap();

        let (btns, roots, labels, _) = build_tools_bar_payload(
            &entries,
            &prefs,
            100.0,
            100.0,
            Some([0.0, 0.0, 1920.0, 1080.0]),
        )
        .expect("payload with folder");
        // Trailing separator suppressed; only the folder remains at top level.
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0]["hasSubmenu"], true);
        assert_eq!(labels[0]["title"], "Group");
        assert_eq!(labels[0]["submenu"].as_array().unwrap().len(), 2);
        assert_eq!(labels[0]["submenu"][0]["id"], 1);
        assert_eq!(labels[0]["submenu"][1]["id"], 2);
        assert_eq!(btns.len(), 3);
        assert_eq!(roots, vec![0, 0, 0]);

        // Disabling both commands hides empty folder -> None.
        prefs.disabled_commands = vec!["ext.a#open".into(), "ext.b#open".into()];
        assert!(
            build_tools_bar_payload(
                &entries,
                &prefs,
                100.0,
                100.0,
                Some([0.0, 0.0, 1920.0, 1080.0])
            )
            .is_none()
        );
        prefs.disabled_commands.clear();

        // Deleting folder promotes children back to top level.
        delete_item(&mut prefs, &fid).unwrap();
        assert!(prefs.tools_folders.is_empty());
        assert!(prefs.tools_order.contains(&"ext.a#open".to_owned()));
        assert!(prefs.tools_order.contains(&"ext.b#open".to_owned()));
    }

    #[test]
    fn command_icon_override_and_separator_insert_after() {
        let entries = vec![
            mk_entry(
                "ext.a",
                "A",
                Some("zap"),
                vec![ExtensionCommand {
                    id: "open".into(),
                    title: "Open A".into(),
                    mode: CommandMode::Panel,
                    icon: None,
                    default_enabled: true,
                }],
            ),
            mk_entry(
                "ext.b",
                "B",
                Some("star"),
                vec![ExtensionCommand {
                    id: "open".into(),
                    title: "Open B".into(),
                    mode: CommandMode::Panel,
                    icon: None,
                    default_enabled: true,
                }],
            ),
        ];
        let mut prefs = Settings::default();
        set_command_icon(&entries, &mut prefs, "ext.a#open", "iconify:lucide:flame").unwrap();
        let items = describe_tools_items(&entries, &prefs);
        let a = items.iter().find(|i| i.id == "ext.a#open").unwrap();
        assert_eq!(a.icon.as_deref(), Some("iconify:lucide:flame"));
        assert_eq!(a.custom_icon.as_deref(), Some("iconify:lucide:flame"));
        assert_eq!(a.default_icon.as_deref(), Some("zap"));

        set_command_icon(&entries, &mut prefs, "ext.a#open", "").unwrap();
        let items = describe_tools_items(&entries, &prefs);
        let a = items.iter().find(|i| i.id == "ext.a#open").unwrap();
        assert_eq!(a.icon.as_deref(), Some("zap"));
        assert_eq!(a.custom_icon, None);

        let top_sep = create_separator(&entries, &mut prefs, None).unwrap();
        assert_eq!(prefs.tools_order[0], top_sep);

        let after_a_sep = create_separator(&entries, &mut prefs, Some("ext.a#open")).unwrap();
        let a_pos = prefs
            .tools_order
            .iter()
            .position(|x| x == "ext.a#open")
            .unwrap();
        assert_eq!(prefs.tools_order[a_pos + 1], after_a_sep);
    }

    #[test]
    fn has_enabled_tools_commands_tracks_enabled_and_disabled_states() {
        let prefs = Settings::default();
        assert!(!has_enabled_tools_commands(&[], &prefs));

        let mut entries = vec![mk_entry(
            "ext.a",
            "A",
            Some("zap"),
            vec![ExtensionCommand {
                id: "open".into(),
                title: "Open A".into(),
                mode: CommandMode::Panel,
                icon: None,
                default_enabled: true,
            }],
        )];
        assert!(has_enabled_tools_commands(&entries, &prefs));

        let mut disabled_cmd_prefs = Settings::default();
        disabled_cmd_prefs
            .disabled_commands
            .push("ext.a#open".into());
        assert!(!has_enabled_tools_commands(&entries, &disabled_cmd_prefs));

        entries[0].state = mioclip_ext::registry::ExtensionState::Disabled;
        assert!(!has_enabled_tools_commands(&entries, &prefs));
    }

    #[test]
    fn dynamic_command_submenu_expands_top_level_and_inside_folder() {
        let dir = std::env::temp_dir().join(format!(
            "mioclip_dyn_cmd_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let pkg = dir.join("ql.mioclipext");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("Config.yaml"),
            "name: Quick Launch\nidentifier: ext.ql\nicon: rocket\ncommands:\n  - id: launch\n    title: Quick Launch\n    icon: rocket\nmodule: main.js\n",
        )
        .unwrap();
        std::fs::write(
            pkg.join("main.js"),
            r#"
module.exports = {
  populateCommand() {
    return [
      { id: "vscode", title: "VS Code", icon: "code" },
      { title: "Work", icon: "folder", children: [{ id: "docs", title: "Docs", icon: "file" }] }
    ];
  }
};
"#,
        )
        .unwrap();
        let entry = mioclip_ext::registry::scan_directory(&dir)
            .unwrap()
            .into_iter()
            .next()
            .expect("scanned entry");
        let prefs = Settings::default();
        let (btns, roots, labels, _) = build_tools_bar_payload(
            std::slice::from_ref(&entry),
            &prefs,
            100.0,
            100.0,
            Some([0.0, 0.0, 1920.0, 1080.0]),
        )
        .expect("dynamic payload");
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0]["hasSubmenu"], true);
        assert_eq!(labels[0]["submenu"].as_array().unwrap().len(), 2);
        assert_eq!(labels[0]["submenu"][0]["id"], 1);
        assert_eq!(labels[0]["submenu"][1]["children"][0]["id"], 2);
        assert_eq!(roots, vec![0, 0, 0]);
        assert!(matches!(
            &btns[1].target,
            LiveAction::ExtensionCommand { extension_id, command_id, item_id }
                if extension_id == "ext.ql" && command_id == "launch" && item_id.as_deref() == Some("vscode")
        ));
        assert!(matches!(
            &btns[2].target,
            LiveAction::ExtensionCommand { extension_id, command_id, item_id }
                if extension_id == "ext.ql" && command_id == "launch" && item_id.as_deref() == Some("docs")
        ));

        // Inside a user folder, dynamic submenu nests cleanly too.
        let mut prefs_folder = Settings::default();
        prefs_folder.tools_folders.push(ExtensionFolder {
            id: "mioclip.tools.folder.ql".into(),
            name: "Apps".into(),
            items: vec!["ext.ql#launch".into()],
            icon: None,
        });
        prefs_folder.tools_order = vec!["mioclip.tools.folder.ql".into()];
        let (btns_f, roots_f, labels_f, _) = build_tools_bar_payload(
            &[entry],
            &prefs_folder,
            100.0,
            100.0,
            Some([0.0, 0.0, 1920.0, 1080.0]),
        )
        .expect("nested dynamic payload");
        assert_eq!(labels_f.len(), 1);
        assert_eq!(labels_f[0]["submenu"][0]["title"], "Quick Launch");
        assert_eq!(labels_f[0]["submenu"][0]["children"][0]["id"], 1);
        assert_eq!(btns_f.len(), 3);
        assert_eq!(roots_f, vec![0, 0, 0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_dynamic_icon_collapses_show_title_into_labeled_prefix() {
        assert_eq!(
            normalize_dynamic_icon(Some("folder"), "zap", true).as_deref(),
            Some("labeled:folder")
        );
        assert_eq!(
            normalize_dynamic_icon(Some("labeled:folder"), "zap", true).as_deref(),
            Some("labeled:folder")
        );
        assert_eq!(
            normalize_dynamic_icon(Some("appicon:/Applications/Code.app"), "zap", false).as_deref(),
            Some("appicon:/Applications/Code.app")
        );
        assert_eq!(
            normalize_dynamic_icon(Some("text"), "zap", true).as_deref(),
            Some("text")
        );
        assert_eq!(
            normalize_dynamic_icon(Some("text:AI"), "zap", true).as_deref(),
            Some("text:AI")
        );
        assert_eq!(
            normalize_dynamic_icon(None, "labeled:folder", false).as_deref(),
            Some("labeled:folder")
        );
    }

    #[test]
    fn tools_bar_separators_attach_to_next_entry_without_empty_items() {
        let dir = std::env::temp_dir().join(format!(
            "mioclip_sep_cmd_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let pkg = dir.join("ql.mioclipext");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("Config.yaml"),
            "name: Quick Launch\nidentifier: ext.ql\nicon: rocket\ncommands:\n  - id: launch\n    title: Quick Launch\n    icon: rocket\nmodule: main.js\n",
        )
        .unwrap();
        std::fs::write(
            pkg.join("main.js"),
            r#"
module.exports = {
  populateCommand() {
    return [
      { separator: true },
      { id: "vscode", title: "VS Code", icon: "code" },
      { separator: true },
      { id: "__manage__", title: "管理快捷启动…", icon: "settings-2" }
    ];
  }
};
"#,
        )
        .unwrap();
        let ql = mioclip_ext::registry::scan_directory(&dir)
            .unwrap()
            .into_iter()
            .next()
            .expect("scanned entry");
        let clip = mk_entry(
            "ext.clip",
            "Clip",
            Some("clipboard"),
            vec![ExtensionCommand {
                id: "open".into(),
                title: "Clip".into(),
                mode: CommandMode::Panel,
                icon: None,
                default_enabled: true,
            }],
        );
        let other = mk_entry(
            "ext.other",
            "Other",
            Some("star"),
            vec![ExtensionCommand {
                id: "run".into(),
                title: "Other".into(),
                mode: CommandMode::Panel,
                icon: None,
                default_enabled: true,
            }],
        );
        let entries = vec![clip, ql, other];

        // 1. Top-level separator + dynamic submenu separator.
        let prefs = Settings {
            tools_order: vec![
                "ext.clip#open".into(),
                "mioclip.tools.separator.1".into(),
                "ext.ql#launch".into(),
            ],
            ..Default::default()
        };
        let (btns, roots, labels, _) = build_tools_bar_payload(
            &entries,
            &prefs,
            100.0,
            100.0,
            Some([0.0, 0.0, 1920.0, 1080.0]),
        )
        .expect("payload with separators");
        assert_eq!(labels.len(), 3);
        assert!(
            labels
                .iter()
                .all(|l| !l["title"].as_str().unwrap_or("").is_empty())
        );
        assert_eq!(labels[0]["title"], "Clip");
        assert_eq!(labels[0]["separator"], false);
        assert_eq!(labels[1]["title"], "Quick Launch");
        assert_eq!(labels[1]["separator"], true);
        assert_eq!(labels[2]["title"], "Other");
        assert_eq!(labels[2]["separator"], false);

        let ql_sub = labels[1]["submenu"].as_array().unwrap();
        assert_eq!(ql_sub.len(), 2);
        assert_eq!(ql_sub[0]["title"], "VS Code");
        assert_eq!(ql_sub[0]["separator"], false);
        assert_eq!(ql_sub[0]["id"], 3);
        assert_eq!(ql_sub[1]["title"], "管理快捷启动…");
        assert_eq!(ql_sub[1]["separator"], true);
        assert_eq!(ql_sub[1]["id"], 4);
        assert_eq!(roots, vec![0, 1, 2, 1, 1]);
        assert!(matches!(
            &btns[4].target,
            LiveAction::ExtensionCommand { extension_id, command_id, item_id }
                if extension_id == "ext.ql" && command_id == "launch" && item_id.as_deref() == Some("__manage__")
        ));

        // 2. Folder submenu separator attaches to next real entry (no empty item).
        let mut prefs_folder = Settings::default();
        prefs_folder.tools_folders.push(ExtensionFolder {
            id: "mioclip.tools.folder.mix".into(),
            name: "Mix".into(),
            items: vec![
                "ext.clip#open".into(),
                "mioclip.tools.separator.in".into(),
                "ext.other#run".into(),
            ],
            icon: None,
        });
        prefs_folder.tools_order = vec!["mioclip.tools.folder.mix".into()];
        let (btns_f, roots_f, labels_f, _) = build_tools_bar_payload(
            &entries,
            &prefs_folder,
            100.0,
            100.0,
            Some([0.0, 0.0, 1920.0, 1080.0]),
        )
        .expect("folder separator payload");
        let f_sub = labels_f[0]["submenu"].as_array().unwrap();
        assert_eq!(f_sub.len(), 2);
        assert_eq!(f_sub[0]["title"], "Clip");
        assert_eq!(f_sub[0]["separator"], false);
        assert_eq!(f_sub[0]["id"], 2);
        assert_eq!(f_sub[1]["title"], "Other");
        assert_eq!(f_sub[1]["separator"], true);
        assert_eq!(f_sub[1]["id"], 3);
        // Top level has Mix (0) + unplaced Quick Launch (1); extra buttons are Mix(2,3) + QL(4,5).
        assert_eq!(labels_f.len(), 2);
        assert_eq!(btns_f.len(), 6);
        assert_eq!(roots_f, vec![0, 1, 0, 0, 1, 1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_disabled_command_is_hidden_until_explicitly_enabled() {
        let entries = vec![mk_entry(
            "ext.say",
            "Say",
            Some("volume2"),
            vec![ExtensionCommand {
                id: "speak-clipboard".into(),
                title: "Read Aloud / Stop".into(),
                mode: CommandMode::Silent,
                icon: Some("volume2".into()),
                default_enabled: false,
            }],
        )];
        let mut prefs = Settings::default();
        assert!(!has_enabled_tools_commands(&entries, &prefs));
        let items = describe_tools_items(&entries, &prefs);
        assert_eq!(items.len(), 1);
        assert!(!items[0].enabled);
        assert!(
            build_tools_bar_payload(
                &entries,
                &prefs,
                100.0,
                100.0,
                Some([0.0, 0.0, 1920.0, 1080.0]),
            )
            .is_none()
        );

        prefs
            .enabled_commands
            .push("ext.say#speak-clipboard".into());
        assert!(has_enabled_tools_commands(&entries, &prefs));
        let (_, _, labels, _) = build_tools_bar_payload(
            &entries,
            &prefs,
            100.0,
            100.0,
            Some([0.0, 0.0, 1920.0, 1080.0]),
        )
        .expect("payload once opted in");
        assert_eq!(labels.len(), 1);
    }
}
