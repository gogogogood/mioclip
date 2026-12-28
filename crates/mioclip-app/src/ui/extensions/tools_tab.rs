//! Independent Tools Bar command layout editor tab inside Extensions Center.
//! Mirrors the Installed Extensions tree UX: `+ ⌄` popover create flow, 3-zone
//! drag-and-drop reordering/nesting, clickable reactive icon picker, inline folder
//! renaming, and global Ctrl/Cmd+Z undo/redo.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

use nsh_base::{PopoverEvent, button, popover, theme};
use nsh_core::{
    element::{ClaimRequest, TouchClaim, input},
    prelude::*,
};

use crate::{
    backend::ToolsLayoutItem,
    i18n::{t_owned, tr},
    ui::{
        controls::{apple_switch, button_tooltip, choice, icon_button, style_toolbar_button},
        icon_picker::{IconPickerState, IconPickerTarget},
        icons::{IconName, icon},
        preferences::ShortcutController,
        shortcut_dialog::{keycap_badges, shortcut_recorder_dialog},
        surface::{style_card_surface, text_muted, text_primary},
    },
};

use super::{DragTreeState, TreeDropTarget, render_icon_glyph};

const ROW_HEIGHT_PX: f32 = 32.0;
const SEPARATOR_HEIGHT_PX: f32 = 26.0;
const ROW_GAP_PX: f32 = 1.0;
const INDENT_STEP_PX: f32 = 20.0;
const MAX_TOOLS_FOLDER_DEPTH: usize = 3;

#[derive(Clone, PartialEq)]
struct ToolsTreeRow {
    item: Rc<ToolsLayoutItem>,
    depth: usize,
    collapsed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RowVisualState {
    dragging: bool,
    into: bool,
    selected: bool,
    depth: usize,
}

fn row_height(row: &ToolsTreeRow) -> f32 {
    if row.item.separator {
        SEPARATOR_HEIGHT_PX
    } else {
        ROW_HEIGHT_PX
    }
}

fn flatten_tools_tree(
    items: &[Rc<ToolsLayoutItem>],
    collapsed: &HashSet<String>,
) -> Vec<ToolsTreeRow> {
    let by_id: HashMap<&str, Rc<ToolsLayoutItem>> = items
        .iter()
        .map(|i| (i.id.as_str(), Rc::clone(i)))
        .collect();

    fn push_subtree(
        by_id: &HashMap<&str, Rc<ToolsLayoutItem>>,
        item: &Rc<ToolsLayoutItem>,
        depth: usize,
        collapsed: &HashSet<String>,
        visiting: &mut HashSet<String>,
        out: &mut Vec<ToolsTreeRow>,
    ) {
        if depth > 4 || !visiting.insert(item.id.clone()) {
            return;
        }
        let is_collapsed = item.folder && collapsed.contains(&item.id);
        out.push(ToolsTreeRow {
            item: Rc::clone(item),
            depth,
            collapsed: is_collapsed,
        });
        if item.folder && !is_collapsed {
            for cid in &item.folder_items {
                if let Some(child) = by_id.get(cid.as_str()) {
                    push_subtree(by_id, child, depth + 1, collapsed, visiting, out);
                }
            }
        }
        visiting.remove(&item.id);
    }

    let mut out = Vec::with_capacity(items.len());
    let mut visiting = HashSet::new();
    for item in items.iter().filter(|i| i.parent_folder.is_none()) {
        push_subtree(&by_id, item, 0, collapsed, &mut visiting, &mut out);
    }
    out
}

fn is_descendant_of(
    by_id: &HashMap<String, Rc<ToolsLayoutItem>>,
    ancestor_id: &str,
    candidate_id: &str,
) -> bool {
    if ancestor_id == candidate_id {
        return true;
    }
    let mut cur = candidate_id;
    let mut seen = HashSet::new();
    while seen.insert(cur) {
        let Some(item) = by_id.get(cur) else {
            return false;
        };
        let Some(parent) = item.parent_folder.as_deref() else {
            return false;
        };
        if parent == ancestor_id {
            return true;
        }
        cur = parent;
    }
    false
}

fn folder_subtree_height(by_id: &HashMap<String, Rc<ToolsLayoutItem>>, id: &str) -> usize {
    fn inner(
        by_id: &HashMap<String, Rc<ToolsLayoutItem>>,
        id: &str,
        seen: &mut HashSet<String>,
    ) -> usize {
        let Some(item) = by_id.get(id).filter(|e| e.folder) else {
            return 0;
        };
        if !seen.insert(id.to_owned()) {
            return 0;
        }
        let mut h = 0usize;
        for cid in &item.folder_items {
            if by_id.get(cid.as_str()).is_some_and(|e| e.folder) {
                h = h.max(1 + inner(by_id, cid, seen));
            }
        }
        seen.remove(id);
        h
    }
    let mut seen = HashSet::new();
    inner(by_id, id, &mut seen)
}

fn compute_drop_target(
    dragging_id: &str,
    dragging_is_folder: bool,
    start_row_idx: usize,
    delta_y: f32,
    rows: &[ToolsTreeRow],
    by_id: &HashMap<String, Rc<ToolsLayoutItem>>,
) -> Option<TreeDropTarget> {
    if rows.is_empty() || start_row_idx >= rows.len() {
        return None;
    }
    let mut start_top = 0.0_f32;
    for r in &rows[..start_row_idx] {
        start_top += row_height(r) + ROW_GAP_PX;
    }
    let start_center = start_top + row_height(&rows[start_row_idx]) * 0.5;
    let cur_y = (start_center + delta_y).max(0.0);

    let mut y = 0.0_f32;
    let mut target_idx = rows.len() - 1;
    let mut target_top = 0.0_f32;
    for (idx, r) in rows.iter().enumerate() {
        let h = row_height(r);
        let next_y = y + h + ROW_GAP_PX;
        if cur_y < next_y || idx + 1 == rows.len() {
            target_idx = idx;
            target_top = y;
            break;
        }
        y = next_y;
    }
    let target = &rows[target_idx];
    let target_h = row_height(target);
    let frac = ((cur_y - target_top) / target_h).clamp(0.0, 1.0);

    if target.item.id == dragging_id {
        return None;
    }
    if dragging_is_folder && is_descendant_of(by_id, dragging_id, &target.item.id) {
        return None;
    }

    if target.item.folder && frac > 0.25 && frac < 0.75 {
        let can_nest = !dragging_is_folder
            || target.depth + 1 + folder_subtree_height(by_id, dragging_id)
                < MAX_TOOLS_FOLDER_DEPTH;
        if can_nest {
            return Some(TreeDropTarget::Into(target.item.id.clone()));
        }
    }

    if dragging_is_folder
        && target.depth + folder_subtree_height(by_id, dragging_id) >= MAX_TOOLS_FOLDER_DEPTH
    {
        return None;
    }

    if frac < 0.5 {
        Some(TreeDropTarget::Before(target_idx))
    } else {
        Some(TreeDropTarget::After(target_idx))
    }
}

fn sibling_move_payload(
    dragging_id: &str,
    target: &TreeDropTarget,
    rows: &[ToolsTreeRow],
    all: &[Rc<ToolsLayoutItem>],
    by_id: &HashMap<String, Rc<ToolsLayoutItem>>,
) -> Option<(Option<String>, usize)> {
    match target {
        TreeDropTarget::Into(fid) => Some((Some(fid.clone()), 0)),
        TreeDropTarget::Before(idx) | TreeDropTarget::After(idx) => {
            let row = rows.get(*idx)?;
            let parent_id = row.item.parent_folder.clone();
            let siblings: Vec<&str> = match parent_id.as_deref() {
                Some(pid) => by_id
                    .get(pid)
                    .map(|p| p.folder_items.iter().map(String::as_str).collect())
                    .unwrap_or_default(),
                None => all
                    .iter()
                    .filter(|e| e.parent_folder.is_none())
                    .map(|e| e.id.as_str())
                    .collect(),
            };
            let pos = siblings.iter().position(|s| *s == row.item.id)?;
            let insert_raw = if matches!(target, TreeDropTarget::After(_)) {
                pos + 1
            } else {
                pos
            };
            let self_pos = siblings.iter().position(|s| *s == dragging_id);
            let adjusted = match self_pos {
                Some(sp) if sp < insert_raw => insert_raw.saturating_sub(1),
                _ => insert_raw,
            };
            Some((parent_id, adjusted))
        }
    }
}

struct ToolsRowCtx {
    row: ReadSignal<ToolsTreeRow>,
    row_idx: ReadSignal<usize>,
    rows_memo: Memo<Rc<Vec<ToolsTreeRow>>>,
    all_items_memo: Memo<Rc<Vec<Rc<ToolsLayoutItem>>>>,
    by_id_memo: Memo<Rc<HashMap<String, Rc<ToolsLayoutItem>>>>,
    searchable_flat: bool,
    draggable: bool,
    picker_state: IconPickerState,
    drag_state: DragTreeState,
    collapsed: Signal<HashSet<String>>,
    selected_id: Signal<Option<String>>,
    reveal_id: Signal<Option<String>>,
    renaming_id: Signal<Option<String>>,
    rename_draft: Signal<String>,
    hk_open: Signal<bool>,
    hk_draft: Signal<String>,
    hk_hint: Signal<Option<String>>,
    hk_target: Signal<Option<(String, String)>>,
    hk_reg: Signal<Option<String>>,
    hk_err: Signal<Option<String>>,
    on_change: crate::ui::ChangeCallback,
}

fn render_tools_row(ctx: ToolsRowCtx) -> View {
    let (id, is_folder, is_sep, ext_id, cmd_id) = ctx.row.with_untracked(|r| {
        (
            r.item.id.clone(),
            r.item.folder,
            r.item.separator,
            r.item.extension_id.clone(),
            r.item.command_id.clone(),
        )
    });
    let row_sig = ctx.row;
    let row_idx_sig = ctx.row_idx;
    let searchable_flat = ctx.searchable_flat;
    let draggable = ctx.draggable;

    let drag_state_bg = ctx.drag_state.clone();
    let id_for_drag = id.clone();
    let id_for_drop = id.clone();
    let id_for_sel = id.clone();
    let sel_sig = ctx.selected_id;

    let visual_state: Memo<RowVisualState> = computed(move || {
        let dragging = drag_state_bg
            .dragging_id
            .with(|d| d.as_deref() == Some(id_for_drag.as_str()));
        let into = draggable
            && is_folder
            && drag_state_bg
                .drop_into_folder
                .with(|d| d.as_deref() == Some(id_for_drop.as_str()));
        let selected = sel_sig.with(|s| s.as_deref() == Some(id_for_sel.as_str()));
        let depth = if searchable_flat {
            0
        } else {
            row_sig.with(|r| r.depth)
        };
        RowVisualState {
            dragging,
            into,
            selected,
            depth,
        }
    });

    let should_reveal = ctx.reveal_id.get_untracked().as_deref() == Some(id.as_str());
    let row_ref = should_reveal.then(element_ref);
    if should_reveal {
        ctx.reveal_id.set(None);
        if let Some(rr) = row_ref {
            spawn(async move {
                timer(Duration::from_millis(20)).await;
                rr.reveal(
                    RevealOptions::default()
                        .vertical(ScrollAlignment::Nearest)
                        .animated(true),
                );
            });
        }
    }

    let mut inner = view()
        .test_id(&format!("tools-row-{id}"))
        .flex_row()
        .items_center()
        .w_full()
        .min_w(px(0.0))
        .h(px(if is_sep {
            SEPARATOR_HEIGHT_PX
        } else {
            ROW_HEIGHT_PX
        }))
        .pr(px(8.0))
        .gap(px(4.0))
        .rounded(px(6.0))
        .hover(|h| {
            h.bg(AdaptiveColor::new(
                rgb(0x000000).opacity(0.04),
                rgb(0xFFFFFF).opacity(0.06),
            ))
        })
        .style_with(move |s| {
            let st = visual_state.get();
            let s = s.pl(px(8.0 + st.depth as f32 * INDENT_STEP_PX));
            let s = if st.dragging { s.opacity(0.45) } else { s };
            if st.into {
                s.border_1()
                    .border_color(move || theme().primary)
                    .bg(move || theme().primary.opacity(0.14))
            } else if st.selected {
                s.bg(move || theme().primary.opacity(0.16))
            } else {
                s
            }
        });

    if let Some(ref rr) = row_ref {
        inner = inner.element_ref(rr);
    }

    if draggable {
        let drag_g = ctx.drag_state.clone();
        let drag_m = ctx.drag_state.clone();
        let drag_r = ctx.drag_state.clone();
        let drag_t = ctx.drag_state.clone();
        let id_g = id.clone();
        let id_m = id.clone();
        let id_r = id.clone();
        let rows_memo = ctx.rows_memo;
        let all_items_memo = ctx.all_items_memo;
        let by_id_memo = ctx.by_id_memo;
        let collapsed_r = ctx.collapsed;
        let on_move = ctx.on_change.clone();
        let drag_dy_offset: Stored<f32> = stored(0.0);

        inner = inner
            .claim_touches(
                TouchClaim::on_move()
                    .capture()
                    .ask(move |req: &ClaimRequest| {
                        if req.event.gesture.delta.y.0.abs() > 5.0
                            || req.event.gesture.delta.x.0.abs() > 5.0
                        {
                            let _ = drag_dy_offset.try_with(|v| *v = req.event.gesture.delta.y.0);
                            req.claim();
                        }
                    }),
            )
            .on_responder_grant(move |ev: &ResponderEvent| {
                if ev.gesture.delta.y.0.abs() > 0.1 {
                    let _ = drag_dy_offset.try_with(|v| *v = 0.0);
                }
                let _ = drag_g.dragging_id.try_set(Some(id_g.clone()));
                let _ = drag_g.drop_target.try_set(None);
            })
            .on_responder_move(move |ev: &ResponderEvent| {
                let Some(start_idx) = untracked(|| row_idx_sig.try_get()) else {
                    return;
                };
                if untracked(|| drag_m.dragging_id.try_get()).is_none() {
                    return;
                }
                let scale = crate::ui::surface::ui_scale().max(0.5);
                let dy =
                    (ev.gesture.delta.y.0 + drag_dy_offset.try_with(|v| *v).unwrap_or(0.0)) / scale;
                let next = rows_memo.with_untracked(|rows| {
                    by_id_memo.with_untracked(|by_id| {
                        compute_drop_target(&id_m, is_folder, start_idx, dy, rows, by_id)
                    })
                });
                if untracked(|| drag_m.drop_target.try_get()).is_some_and(|cur| cur != next) {
                    let _ = drag_m.drop_target.try_set(next);
                }
            })
            .on_responder_release(move |_: &ResponderEvent| {
                let _ = drag_dy_offset.try_with(|v| *v = 0.0);
                let Some(target) = untracked(|| drag_r.drop_target.try_get()) else {
                    return;
                };
                let _ = drag_r.dragging_id.try_set(None);
                let _ = drag_r.drop_target.try_set(None);
                if let Some(tgt) = target
                    && let Some((parent_id, index)) = rows_memo.with_untracked(|rows| {
                        all_items_memo.with_untracked(|all| {
                            by_id_memo.with_untracked(|by_id| {
                                sibling_move_payload(&id_r, &tgt, rows, all, by_id)
                            })
                        })
                    })
                {
                    if let TreeDropTarget::Into(ref fid) = tgt
                        && let Some(mut set) = untracked(|| collapsed_r.try_get())
                    {
                        set.remove(fid);
                        let _ = collapsed_r.try_set(set);
                    }
                    let payload = serde_json::json!({
                        "id": id_r,
                        "targetParent": parent_id,
                        "targetIndex": index,
                    });
                    on_move("toolsTreeMove", &payload.to_string(), true);
                }
            })
            .on_responder_terminate(move |_: &ResponderEvent| {
                let _ = drag_dy_offset.try_with(|v| *v = 0.0);
                let _ = drag_t.dragging_id.try_set(None);
                let _ = drag_t.drop_target.try_set(None);
            });
    }

    if is_sep {
        let id_sep_del = id.clone();
        let id_sep_sel = id;
        let sel_sep = ctx.selected_id;
        let ch_del = ctx.on_change;
        return inner
            .child(view().w(px(18.0)).flex_shrink_0())
            .child(
                button()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(22.0))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .bg(rgb(0x000000).opacity(0.0))
                    .on_press(move || sel_sep.set(Some(id_sep_sel.clone())))
                    .child(view().flex_1().h(px(1.0)).bg(move || theme().border))
                    .child(
                        text(|| t_owned("分隔线"))
                            .text_size(px(10.5))
                            .text_color(text_muted),
                    )
                    .child(view().flex_1().h(px(1.0)).bg(move || theme().border)),
            )
            .child(
                icon_button(
                    IconName::Trash,
                    move || t_owned("移除"),
                    false,
                    true,
                    false,
                    move || ch_del("toolsFolderDelete", &id_sep_del, false),
                )
                .w(px(22.0))
                .h(px(22.0)),
            );
    }

    let chevron_slot: AnyElement = if is_folder && !searchable_flat {
        let fid_c = id.clone();
        let toggle_tid = format!("tools-toggle-folder-{id}");
        let collapsed_sig = ctx.collapsed;
        when(
            move || row_sig.with(|r| !r.item.folder_items.is_empty()),
            move || {
                let fid_c = fid_c.clone();
                button()
                    .test_id(&toggle_tid)
                    .accessibility_label(move || {
                        Some(SharedString::from(if row_sig.with(|r| r.collapsed) {
                            tr("展开文件夹", "Expand folder")
                        } else {
                            tr("折叠文件夹", "Collapse folder")
                        }))
                    })
                    .w(px(18.0))
                    .h(px(22.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .hover(|s| s.bg(move || theme().muted))
                    .on_press(move || {
                        collapsed_sig.update(|set| {
                            if !set.remove(&fid_c) {
                                set.insert(fid_c.clone());
                            }
                        });
                    })
                    .child(
                        when(
                            move || row_sig.with(|r| r.collapsed),
                            || icon(IconName::ChevronRight, 12.0, 2.0, text_muted),
                        )
                        .otherwise(|| icon(IconName::ChevronDown, 12.0, 2.0, text_muted)),
                    )
            },
        )
        .otherwise(|| view().w(px(18.0)).flex_shrink_0())
        .into_element()
    } else {
        view().w(px(18.0)).flex_shrink_0().into_element()
    };

    let picker_st = ctx.picker_state;
    let icon_tid = format!("tools-icon-btn-{id}");
    let fallback_icon = if is_folder {
        IconName::Folder
    } else {
        IconName::Zap
    };
    let icon_el = button()
        .test_id(&icon_tid)
        .accessibility_label(move || {
            Some(SharedString::from(format!(
                "{} {}",
                t_owned("自定义图标"),
                row_sig.with(|r| r.item.title.clone())
            )))
        })
        .tooltip(button_tooltip(move || t_owned("自定义图标")))
        .w(px(22.0))
        .h(px(22.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .hover(|s| s.bg(move || theme().muted))
        .style_with(move |s| {
            let active = is_folder || row_sig.with(|r| r.item.enabled);
            s.opacity(if active { 1.0 } else { 0.48 })
        })
        .on_press(move || {
            let target = row_sig.with_untracked(|r| IconPickerTarget {
                id: r.item.id.clone(),
                title: r.item.title.clone(),
                icon: r.item.icon.clone().or_else(|| {
                    if is_folder {
                        Some("labeled:folder".into())
                    } else {
                        r.item.default_icon.clone()
                    }
                }),
                custom_icon: r.item.custom_icon.clone(),
                default_icon: if is_folder {
                    Some("labeled:folder".into())
                } else {
                    r.item.default_icon.clone()
                },
            });
            picker_st.open(target);
        })
        .child(dynamic(move || {
            let (icon_val, active) = row_sig.with(|r| {
                let raw = r
                    .item
                    .icon
                    .clone()
                    .or_else(|| r.item.default_icon.clone())
                    .unwrap_or_else(|| {
                        if is_folder {
                            "folder".to_owned()
                        } else {
                            "zap".to_owned()
                        }
                    });
                (raw, is_folder || r.item.enabled)
            });
            render_icon_glyph(&icon_val, active, 15.0, fallback_icon)
        }));

    if is_folder {
        let fid_ren = id.clone();
        let fid_ren_ok = id.clone();
        let fid_ren_btn = id.clone();
        let fid_del = id.clone();
        let fid_click = id;
        let renaming_sig = ctx.renaming_id;
        let rename_draft = ctx.rename_draft;
        let ch_ren = ctx.on_change.clone();
        let ch_del = ctx.on_change;
        let sel_folder = ctx.selected_id;
        let collapsed_folder = ctx.collapsed;
        let is_renaming = move || renaming_sig.get().as_deref() == Some(fid_ren.as_str());

        return inner
            .child(chevron_slot)
            .child(icon_el)
            .child(
                when(is_renaming, move || {
                    let ch_sub = ch_ren.clone();
                    let fid_sub = fid_ren_ok.clone();
                    input()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(24.0))
                        .px(px(6.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(move || theme().primary)
                        .value(move || rename_draft.get())
                        .on_change(move |v: &str| rename_draft.set(v.to_string()))
                        .on_submit(move |_: &str| {
                            let val = rename_draft.get_untracked().trim().to_owned();
                            if !val.is_empty() {
                                let payload = serde_json::json!([fid_sub, val]).to_string();
                                ch_sub("toolsFolderRename", &payload, true);
                            }
                            renaming_sig.set(None);
                        })
                })
                .otherwise(move || {
                    let fid_click = fid_click.clone();
                    button()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(26.0))
                        .flex_row()
                        .items_center()
                        .justify_start()
                        .gap(px(6.0))
                        .bg(rgb(0x000000).opacity(0.0))
                        .on_press(move || {
                            sel_folder.set(Some(fid_click.clone()));
                            let has_children =
                                row_sig.with_untracked(|r| !r.item.folder_items.is_empty());
                            if !searchable_flat && has_children {
                                collapsed_folder.update(|set| {
                                    if !set.remove(&fid_click) {
                                        set.insert(fid_click.clone());
                                    }
                                });
                            }
                        })
                        .child(
                            text(move || {
                                row_sig.with(|r| SharedString::from(r.item.title.clone()))
                            })
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary)
                            .number_of_lines(1)
                            .truncate(),
                        )
                        .child(
                            text(move || {
                                row_sig.with(|r| {
                                    SharedString::from(r.item.folder_items.len().to_string())
                                })
                            })
                            .text_size(px(11.0))
                            .text_color(text_muted),
                        )
                }),
            )
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .flex_shrink_0()
                    .child(
                        icon_button(
                            IconName::Edit,
                            move || t_owned("重命名文件夹"),
                            false,
                            false,
                            false,
                            move || {
                                let title = row_sig.with_untracked(|r| r.item.title.clone());
                                rename_draft.set(title);
                                renaming_sig.set(Some(fid_ren_btn.clone()));
                            },
                        )
                        .w(px(22.0))
                        .h(px(22.0)),
                    )
                    .child(
                        icon_button(
                            IconName::Trash,
                            move || t_owned("删除"),
                            false,
                            true,
                            false,
                            move || ch_del("toolsFolderDelete", &fid_del, false),
                        )
                        .w(px(22.0))
                        .h(px(22.0)),
                    ),
            );
    }

    // Command row
    let id_sel_cmd = id.clone();
    let sel_cmd = ctx.selected_id;
    let ext_id_tg = ext_id.clone();
    let cmd_id_tg = cmd_id.clone();
    let ch_tg = ctx.on_change;
    let hk_target = ctx.hk_target;
    let hk_reg = ctx.hk_reg;
    let hk_draft = ctx.hk_draft;
    let hk_hint = ctx.hk_hint;
    let hk_err = ctx.hk_err;
    let hk_open = ctx.hk_open;
    let hk_btn_tid = format!("tools-cmd-hotkey-{id}");

    inner
        .child(chevron_slot)
        .child(icon_el)
        .child(
            button()
                .flex_1()
                .min_w(px(0.0))
                .h(px(26.0))
                .flex_row()
                .items_center()
                .justify_start()
                .gap(px(6.0))
                .bg(rgb(0x000000).opacity(0.0))
                .on_press(move || sel_cmd.set(Some(id_sel_cmd.clone())))
                .child(
                    text(move || row_sig.with(|r| SharedString::from(r.item.title.clone())))
                        .text_size(px(13.0))
                        .text_color(move || {
                            if row_sig.with(|r| r.item.enabled) {
                                theme().foreground
                            } else {
                                theme().foreground.opacity(0.48)
                            }
                        })
                        .number_of_lines(1)
                        .truncate(),
                )
                .child(when(
                    move || {
                        row_sig.with(|r| {
                            r.item.title != r.item.extension_name
                                && !r.item.extension_name.is_empty()
                        })
                    },
                    move || {
                        text(move || {
                            row_sig.with(|r| SharedString::from(r.item.extension_name.clone()))
                        })
                        .text_size(px(11.0))
                        .text_color(text_muted)
                        .number_of_lines(1)
                        .truncate()
                    },
                )),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_shrink_0()
                .child(
                    button()
                        .test_id(&hk_btn_tid)
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(AdaptiveColor::new(
                            rgb(0x000000).opacity(0.08),
                            rgb(0xFFFFFF).opacity(0.10),
                        ))
                        .bg(AdaptiveColor::new(
                            rgb(0xFFFFFF).opacity(0.7),
                            rgb(0xFFFFFF).opacity(0.06),
                        ))
                        .items_center()
                        .justify_center()
                        .on_press(move || {
                            let cur_hk = row_sig
                                .with_untracked(|r| r.item.hotkey.clone().unwrap_or_default());
                            hk_target.set(Some((ext_id.clone(), cmd_id.clone())));
                            hk_reg.set((!cur_hk.is_empty()).then(|| cur_hk.clone()));
                            hk_draft.set(cur_hk);
                            hk_hint.set(None);
                            hk_err.set(None);
                            hk_open.set(true);
                        })
                        .child(dynamic(move || {
                            let hk_cur =
                                row_sig.with(|r| r.item.hotkey.clone().unwrap_or_default());
                            let _ = crate::i18n::language();
                            untracked(|| {
                                if hk_cur.trim().is_empty() {
                                    text(|| SharedString::from(tr("设置快捷键", "Set shortcut")))
                                        .text_size(px(11.0))
                                        .text_color(text_muted)
                                        .into_element()
                                } else {
                                    keycap_badges(&hk_cur, false).into_element()
                                }
                            })
                        })),
                )
                .child(apple_switch(
                    true,
                    move || row_sig.with(|r| SharedString::from(r.item.title.clone())),
                    move || row_sig.with(|r| r.item.enabled),
                    false,
                    move |next| {
                        let payload = serde_json::json!([ext_id_tg, cmd_id_tg]).to_string();
                        ch_tg("extCommandEnabled", &payload, next);
                    },
                )),
        )
}

pub(super) struct ToolsTabParams {
    pub(super) get_items: Rc<dyn Fn() -> Vec<ToolsLayoutItem>>,
    pub(super) picker_state: IconPickerState,
    pub(super) on_change: crate::ui::ChangeCallback,
}

pub(super) fn tools_commands_view(params: ToolsTabParams) -> impl IntoElement {
    let search = signal(String::new());
    let collapsed = signal(HashSet::<String>::new());
    let selected_id = signal(None::<String>);
    let reveal_id = signal(None::<String>);
    let add_menu_open = signal(false);
    let renaming_id = signal(None::<String>);
    let rename_draft = signal(String::new());
    let drag_state = DragTreeState::new();

    let hk_open = signal(false);
    let hk_draft = signal(String::new());
    let hk_hint = signal(None::<String>);
    let hk_target = signal(None::<(String, String)>);
    let hk_reg = signal(None::<String>);
    let hk_pending = signal(false);
    let hk_err = signal(None::<String>);

    let ch_hk = params.on_change.clone();
    let hk_ctrl = ShortcutController {
        registered: hk_reg,
        pending: hk_pending,
        error: hk_err,
        bind_fn: Rc::new(
            move |spec: String,
                  enable: bool,
                  save: bool,
                  on_done: Option<Box<dyn FnOnce(bool)>>| {
                let trimmed = spec.trim().to_owned();
                let next_val = if enable { trimmed.as_str() } else { "" };
                if save && let Some((ext_id, cmd_id)) = hk_target.get_untracked() {
                    let payload = serde_json::json!([ext_id, cmd_id, next_val]).to_string();
                    ch_hk("commandHotkey", &payload, enable && !trimmed.is_empty());
                }
                let _ = hk_reg.try_set(if enable && !trimmed.is_empty() {
                    Some(trimmed)
                } else {
                    None
                });
                if let Some(cb) = on_done {
                    cb(true);
                }
            },
        ),
        pause_fn: Rc::new(|| {}),
        resume_fn: Rc::new(|| {}),
    };

    let get_items_memo = params.get_items;
    let items_rc: Memo<Rc<Vec<Rc<ToolsLayoutItem>>>> =
        computed(move || Rc::new(get_items_memo().into_iter().map(Rc::new).collect()));
    let by_id_memo: Memo<Rc<HashMap<String, Rc<ToolsLayoutItem>>>> = computed(move || {
        items_rc.with(|all| Rc::new(all.iter().map(|i| (i.id.clone(), Rc::clone(i))).collect()))
    });
    let searching: Memo<bool> = computed(move || !search.get().trim().is_empty());

    let tree_rows: Memo<Rc<Vec<ToolsTreeRow>>> = computed(move || {
        let col_set = collapsed.get();
        items_rc.with(|all| Rc::new(flatten_tools_tree(all, &col_set)))
    });
    let search_rows: Memo<Rc<Vec<ToolsTreeRow>>> = computed(move || {
        let q = search.get().trim().to_ascii_lowercase();
        if q.is_empty() {
            return Rc::new(Vec::new());
        }
        items_rc.with(|all| {
            Rc::new(
                all.iter()
                    .filter(|i| {
                        !i.separator
                            && !i.folder
                            && (i.title.to_ascii_lowercase().contains(&q)
                                || i.extension_name.to_ascii_lowercase().contains(&q)
                                || i.extension_id.to_ascii_lowercase().contains(&q))
                    })
                    .map(|i| ToolsTreeRow {
                        item: Rc::clone(i),
                        depth: 0,
                        collapsed: false,
                    })
                    .collect(),
            )
        })
    });

    let drag_state_line = drag_state.clone();
    let drop_line_pos: Memo<Option<(i32, i32)>> = computed(move || {
        let target = drag_state_line.drop_target.get()?;
        let (idx, after) = match target {
            TreeDropTarget::Before(i) => (i, false),
            TreeDropTarget::After(i) => (i, true),
            TreeDropTarget::Into(_) => return None,
        };
        tree_rows.with(|rows| {
            let row = rows.get(idx)?;
            let mut y = 0.0_f32;
            for r in &rows[..idx] {
                y += row_height(r) + ROW_GAP_PX;
            }
            if after {
                y += row_height(row);
            }
            let left = 10.0 + row.depth as f32 * INDENT_STEP_PX;
            Some((y.round() as i32 - 1, left.round() as i32))
        })
    });

    let ch_folder = params.on_change.clone();
    let ch_sep = params.on_change.clone();
    let add_menu = popover()
        .open(move || add_menu_open.get())
        .on_open_change(move |ev: &PopoverEvent| {
            if let PopoverEvent::OpenChange(next, _) = ev {
                add_menu_open.set(*next);
            }
        })
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(5.0))
        .popup_style(|s| {
            s.rounded(px(8.0))
                .p(px(4.0))
                .border_1()
                .border_color(move || theme().border)
                .bg(move || theme().popover)
                .shadow_lg()
        })
        .trigger(
            style_toolbar_button(button())
                .test_id("tools-add-menu")
                .flex_row()
                .gap(px(2.0))
                .px_2()
                .accessibility_label(move || Some(SharedString::from(tr("新建", "New"))))
                .tooltip(button_tooltip(move || {
                    SharedString::from(tr("新建", "New"))
                }))
                .child(icon(IconName::Plus, 15.0, 2.0, move || theme().foreground))
                .child(icon(IconName::ChevronDown, 11.0, 1.8, move || {
                    theme().muted_foreground
                })),
        )
        .child(
            view()
                .gap(px(4.0))
                .child(
                    choice(
                        Some(IconName::FolderPlus),
                        move || SharedString::from(tr("新建文件夹", "New folder")),
                        false,
                        false,
                        move || {
                            add_menu_open.set(false);
                            let (before_ids, anchor) = items_rc.with_untracked(|before_list| {
                                let ids: HashSet<String> = before_list
                                    .iter()
                                    .filter(|e| e.folder)
                                    .map(|e| e.id.clone())
                                    .collect();
                                let anc = selected_id
                                    .get_untracked()
                                    .filter(|sid| before_list.iter().any(|e| &e.id == sid));
                                (ids, anc)
                            });
                            let payload = anchor
                                .map(|a| serde_json::json!({ "after": a }).to_string())
                                .unwrap_or_default();
                            ch_folder("toolsFolderCreate", &payload, true);
                            search.set(String::new());
                            if let Some(new_id) = items_rc.with_untracked(|after| {
                                after
                                    .iter()
                                    .find(|e| e.folder && !before_ids.contains(&e.id))
                                    .map(|e| e.id.clone())
                            }) {
                                selected_id.set(Some(new_id.clone()));
                                reveal_id.set(Some(new_id));
                            }
                        },
                    )
                    .test_id("tools-new-folder-btn"),
                )
                .child(
                    choice(
                        Some(IconName::SeparatorVertical),
                        move || SharedString::from(tr("新建分隔符", "New divider")),
                        false,
                        false,
                        move || {
                            add_menu_open.set(false);
                            let (before_ids, anchor) = items_rc.with_untracked(|before_list| {
                                let ids: HashSet<String> = before_list
                                    .iter()
                                    .filter(|e| e.separator)
                                    .map(|e| e.id.clone())
                                    .collect();
                                let anc = selected_id
                                    .get_untracked()
                                    .filter(|sid| before_list.iter().any(|e| &e.id == sid));
                                (ids, anc)
                            });
                            ch_sep(
                                "toolsSeparatorCreate",
                                anchor.as_deref().unwrap_or(""),
                                true,
                            );
                            search.set(String::new());
                            if let Some(new_id) = items_rc.with_untracked(|after| {
                                after
                                    .iter()
                                    .find(|e| e.separator && !before_ids.contains(&e.id))
                                    .map(|e| e.id.clone())
                            }) {
                                selected_id.set(Some(new_id.clone()));
                                reveal_id.set(Some(new_id));
                            }
                        },
                    )
                    .test_id("tools-new-separator-btn"),
                ),
        );

    let toolbar = view()
        .gap(px(12.0))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .flex_wrap()
                .child(add_menu),
        )
        .child(
            view().flex_row().child(
                input()
                    .test_id("tools-cmd-search")
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(36.0))
                    .rounded_md()
                    .border_1()
                    .border_color(move || theme().border)
                    .bg(move || theme().card)
                    .px_3()
                    .text_size(px(13.0))
                    .text_color(move || theme().foreground)
                    .placeholder_color(Hsla::from(rgb(0x8E8E93)))
                    .placeholder(|| t_owned("搜索工具命令…").to_string())
                    .value(move || search.get())
                    .on_change(move |v: &str| search.set(v.to_string())),
            ),
        );

    let on_change_rows = params.on_change;
    let picker_rows = params.picker_state;

    view()
        .gap(px(12.0))
        .child(toolbar)
        .child(
            view()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .flex_wrap()
                        .px_1()
                        .child(
                            text(|| t_owned("工具栏命令"))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().muted_foreground),
                        )
                        .child(
                            text(|| {
                                t_owned(
                                    "拖动调整顺序或拖入文件夹；与扩展详情中的开关和快捷键实时同步",
                                )
                            })
                            .min_w(px(0.0))
                            .text_size(px(11.0))
                            .text_color(move || theme().muted_foreground.opacity(0.8)),
                        ),
                )
                .child(
                    when(move || searching.get(), {
                        let drag_state = drag_state.clone();
                        let on_change_rows = on_change_rows.clone();
                        move || {
                            let drag_state = drag_state.clone();
                            let on_change_rows = on_change_rows.clone();
                            style_card_surface(view())
                                .test_id("tools-commands-list")
                                .px(px(6.0))
                                .py(px(6.0))
                                .gap(px(1.0))
                                .child(
                                    when(
                                        move || search_rows.with(|r| r.is_empty()),
                                        || {
                                            text(|| t_owned("没有匹配的工具命令"))
                                                .py_6()
                                                .px_2()
                                                .text_size(px(13.0))
                                                .text_color(text_muted)
                                        },
                                    )
                                    .otherwise(move || {
                                        let drag_state = drag_state.clone();
                                        let on_change_rows = on_change_rows.clone();
                                        each(
                                            move || search_rows.with(|r| r.as_ref().clone()),
                                            |r: &ToolsTreeRow| r.item.id.clone(),
                                            move |row_sig, idx_sig| {
                                                render_tools_row(ToolsRowCtx {
                                                    row: row_sig,
                                                    row_idx: idx_sig,
                                                    rows_memo: search_rows,
                                                    all_items_memo: items_rc,
                                                    by_id_memo,
                                                    searchable_flat: true,
                                                    draggable: false,
                                                    picker_state: picker_rows,
                                                    drag_state: drag_state.clone(),
                                                    collapsed,
                                                    selected_id,
                                                    reveal_id,
                                                    renaming_id,
                                                    rename_draft,
                                                    hk_open,
                                                    hk_draft,
                                                    hk_hint,
                                                    hk_target,
                                                    hk_reg,
                                                    hk_err,
                                                    on_change: on_change_rows.clone(),
                                                })
                                            },
                                        )
                                    }),
                                )
                        }
                    })
                    .otherwise({
                        let drag_state = drag_state.clone();
                        let on_change_rows = on_change_rows.clone();
                        move || {
                            let drag_state = drag_state.clone();
                            let on_change_rows = on_change_rows.clone();
                            style_card_surface(view())
                                .test_id("tools-commands-list")
                                .px(px(6.0))
                                .py(px(6.0))
                                .child(
                                    when(
                                        move || tree_rows.with(|r| r.is_empty()),
                                        || {
                                            text(|| t_owned("暂无已启用的工具命令扩展"))
                                                .py_6()
                                                .px_2()
                                                .text_size(px(13.0))
                                                .text_color(text_muted)
                                        },
                                    )
                                    .otherwise(move || {
                                        let drag_state = drag_state.clone();
                                        let on_change_rows = on_change_rows.clone();
                                        view()
                                            .relative()
                                            .gap(px(1.0))
                                            .child(each(
                                                move || tree_rows.with(|r| r.as_ref().clone()),
                                                |r: &ToolsTreeRow| r.item.id.clone(),
                                                move |row_sig, idx_sig| {
                                                    render_tools_row(ToolsRowCtx {
                                                        row: row_sig,
                                                        row_idx: idx_sig,
                                                        rows_memo: tree_rows,
                                                        all_items_memo: items_rc,
                                                        by_id_memo,
                                                        searchable_flat: false,
                                                        draggable: true,
                                                        picker_state: picker_rows,
                                                        drag_state: drag_state.clone(),
                                                        collapsed,
                                                        selected_id,
                                                        reveal_id,
                                                        renaming_id,
                                                        rename_draft,
                                                        hk_open,
                                                        hk_draft,
                                                        hk_hint,
                                                        hk_target,
                                                        hk_reg,
                                                        hk_err,
                                                        on_change: on_change_rows.clone(),
                                                    })
                                                },
                                            ))
                                            .child(when(
                                                move || drop_line_pos.get().is_some(),
                                                move || {
                                                    view()
                                                        .absolute()
                                                        .right(px(8.0))
                                                        .h(px(2.0))
                                                        .rounded_full()
                                                        .bg(move || theme().primary)
                                                        .style_with(move |s| {
                                                            if let Some((y, left)) =
                                                                drop_line_pos.get()
                                                            {
                                                                s.top(px(y as f32))
                                                                    .left(px(left as f32))
                                                            } else {
                                                                s
                                                            }
                                                        })
                                                },
                                            ))
                                    }),
                                )
                        }
                    }),
                ),
        )
        .child(shortcut_recorder_dialog(
            hk_open, hk_draft, hk_hint, hk_ctrl,
        ))
}
