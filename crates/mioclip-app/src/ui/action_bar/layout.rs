//! Metrics, sizing, overflow collapsing, and overlay layout geometry.

use super::*;

pub const BAR_HEIGHT: f32 = 40.0;
pub const BAR_PAD_X: f32 = 16.0;
pub const BAR_PAD_TOP: f32 = 12.0;
pub const BAR_PAD_BOTTOM: f32 = 18.0;
pub const CONFIRM_PILL_MIN_WIDTH: f32 = 136.0;

/// Dimensional metrics for a toolbar display size preset.
/// Spacing, padding, margins, separator width, and `DROP_GAP` stay constant across presets;
/// `icon_btn_w - icon_size` stays at `12.0` so icon-to-icon gaps never grow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarMetrics {
    pub bar_h: f32,
    pub btn_h: f32,
    pub icon_btn_w: f32,
    pub min_text_btn_w: f32,
    pub icon_size: f32,
    pub font_size: f32,
    pub pill_radius: f32,
    pub btn_radius: f32,
    pub sep_h: f32,
    pub scale: f32,
}

impl BarMetrics {
    pub const fn for_size(raw: u8) -> Self {
        Self::for_size_scaled(raw, 1.0)
    }

    pub const fn for_size_scaled(raw: u8, scale: f32) -> Self {
        let base = match raw {
            0 => Self {
                bar_h: 36.0,
                btn_h: 30.0,
                icon_btn_w: 28.0,
                min_text_btn_w: 32.0,
                icon_size: 16.0,
                font_size: 11.5,
                pill_radius: 9.5,
                btn_radius: 7.0,
                sep_h: 15.0,
                scale: 1.0,
            },
            2 => Self {
                bar_h: 44.0,
                btn_h: 38.0,
                icon_btn_w: 32.0,
                min_text_btn_w: 32.0,
                icon_size: 20.0,
                font_size: 13.5,
                pill_radius: 11.5,
                btn_radius: 8.5,
                sep_h: 19.0,
                scale: 1.0,
            },
            3 => Self {
                bar_h: 48.0,
                btn_h: 42.0,
                icon_btn_w: 34.0,
                min_text_btn_w: 32.0,
                icon_size: 22.0,
                font_size: 14.5,
                pill_radius: 12.5,
                btn_radius: 9.0,
                sep_h: 21.0,
                scale: 1.0,
            },
            _ => Self {
                bar_h: 40.0,
                btn_h: 34.0,
                icon_btn_w: 30.0,
                min_text_btn_w: 32.0,
                icon_size: 18.0,
                font_size: 12.5,
                pill_radius: 10.5,
                btn_radius: 8.0,
                sep_h: 17.0,
                scale: 1.0,
            },
        };
        Self {
            bar_h: base.bar_h * scale,
            btn_h: base.btn_h * scale,
            icon_btn_w: base.icon_btn_w * scale,
            min_text_btn_w: base.min_text_btn_w * scale,
            icon_size: base.icon_size * scale,
            font_size: base.font_size * scale,
            pill_radius: base.pill_radius * scale,
            btn_radius: base.btn_radius * scale,
            sep_h: base.sep_h * scale,
            scale,
        }
    }
}

impl Default for BarMetrics {
    fn default() -> Self {
        Self::for_size(1)
    }
}

pub const DROP_GAP: f32 = 4.0;
pub(super) const SCREEN_MARGIN: f32 = 8.0;
/// Logical distance (DIP) outside the toolbar's visual AABB beyond which the
/// bar auto-dismisses after [`BAR_AWAY_DISMISS_MS`].
pub const BAR_AWAY_DISMISS_DISTANCE_DIP: f32 = 150.0;
/// Delay before auto-dismissing when the cursor stays beyond
/// [`BAR_AWAY_DISMISS_DISTANCE_DIP`].
pub const BAR_AWAY_DISMISS_MS: u64 = 500;

/// Returns the visible bounding box `[left, top, right, bottom]` in logical DIP
/// covering the main pill and any expanded submenu panels (excluding shadow padding
/// and any reserved transparent cascade headroom).
pub fn overlay_visual_aabb(layout: &OverlayLayout) -> [f32; 4] {
    layout.visual_aabb
}

/// Euclidean distance in logical DIP from `(cx, cy)` to `aabb` (`0.0` when inside).
pub fn aabb_distance_dip(cx: f32, cy: f32, aabb: [f32; 4]) -> f32 {
    let [left, top, right, bottom] = aabb;
    let dx = (left - cx).max(0.0).max(cx - right);
    let dy = (top - cy).max(0.0).max(cy - bottom);
    dx.hypot(dy)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarPlace {
    Above,
    Below,
}

impl BarPlace {
    pub fn parse(raw: Option<&str>) -> Self {
        if raw == Some("above") {
            Self::Above
        } else {
            Self::Below
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActionBarState {
    pub x: f64,
    pub y: f64,
    pub rev: u32,
    pub place: BarPlace,
    pub labels: Vec<ActionOffer>,
    pub is_tools_bar: bool,
    pub work_area: Option<[f32; 4]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultBubbleState {
    pub x: f64,
    pub y: f64,
    pub rev: u32,
    pub place: BarPlace,
    pub text: String,
    pub ok: bool,
    pub pastable: bool,
    pub large: bool,
    pub preview: bool,
    pub image_svg: Option<String>,
    pub image_data_uri: Option<String>,
    pub image_file_path: Option<String>,
    pub image_size: Option<(f32, f32)>,
    pub bubble_id: u64,
    pub window: mioclip_exec::BubbleWindowOpts,
    pub ui_doc: Option<mioclip_exec::ui::UiDoc>,
    pub work_area: Option<[f32; 4]>,
}

impl Default for ActionBarState {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            rev: 0,
            place: BarPlace::Below,
            labels: Vec::new(),
            is_tools_bar: false,
            work_area: None,
        }
    }
}

pub const LABELED_ICON_PREFIX: &str = "labeled:";

/// Splits an optional `"labeled:"` prefix from an icon spec, preserving colons in
/// `iconify:`, `appicon:`, and inline `<svg xmlns="...">`.
pub fn split_labeled_icon(raw: Option<&str>) -> (Option<&str>, bool) {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, false);
    };
    if trimmed
        .get(..LABELED_ICON_PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(LABELED_ICON_PREFIX))
    {
        let rest = trimmed[LABELED_ICON_PREFIX.len()..].trim();
        ((!rest.is_empty()).then_some(rest), true)
    } else {
        (Some(trimmed), false)
    }
}

/// Formats an icon value with or without the `"labeled:"` prefix (never doubling it).
pub fn format_labeled_icon(icon: &str, show_title: bool) -> String {
    let (base, _) = split_labeled_icon(Some(icon));
    let Some(base) = base else {
        return String::new();
    };
    if show_title {
        format!("{LABELED_ICON_PREFIX}{base}")
    } else {
        base.to_owned()
    }
}

pub fn custom_text_caption(raw: Option<&str>) -> Option<String> {
    let (inner, _) = split_labeled_icon(raw);
    let trimmed = inner?;
    if !trimmed
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("text:"))
    {
        return None;
    }
    let rest = &trimmed[5..];
    let label: String = rest.trim().chars().take(16).collect();
    (!label.is_empty()).then_some(label)
}

pub(super) fn is_text_forced(raw: Option<&str>) -> bool {
    let (inner, _) = split_labeled_icon(raw);
    let Some(trimmed) = inner else {
        return false;
    };
    trimmed.eq_ignore_ascii_case("text")
        || trimmed.eq_ignore_ascii_case("none")
        || custom_text_caption(Some(trimmed)).is_some()
}

pub(super) fn icon_for(action: &ActionOffer) -> Option<IconName> {
    let (inner, _) = split_labeled_icon(action.icon.as_deref());
    if is_text_forced(inner) {
        None
    } else {
        resolve_icon_name(inner)
    }
}

pub(super) fn entry_has_visual_icon(raw: Option<&str>) -> bool {
    let (inner, _) = split_labeled_icon(raw);
    valid_inline_svg(inner).is_some()
        || parse_iconify_id(inner).is_some()
        || crate::backend::app_icon::parse_app_icon_path(inner).is_some()
        || (!is_text_forced(inner) && resolve_icon_name(inner).is_some())
}

fn estimate_text_width(cap: &str, m: BarMetrics) -> f32 {
    cap.chars()
        .map(|c| {
            if (c as u32) > 127 {
                13.5 * m.scale
            } else {
                7.8 * m.scale
            }
        })
        .sum()
}

fn item_width_for(icon: Option<&str>, caption: &str, m: BarMetrics) -> f32 {
    let (_, labeled_prefix) = split_labeled_icon(icon);
    let has_icon = entry_has_visual_icon(icon);
    let wants_title = labeled_prefix && !caption.trim().is_empty();
    if has_icon && !wants_title {
        m.icon_btn_w
    } else if has_icon && wants_title {
        let text_w = estimate_text_width(caption, m);
        (13.0 * m.scale + m.icon_size + 4.0 * m.scale + text_w)
            .round()
            .clamp(m.min_text_btn_w + m.icon_size, 168.0 * m.scale)
    } else {
        let text_w = estimate_text_width(caption, m);
        (10.0 * m.scale + text_w)
            .round()
            .clamp(m.min_text_btn_w, 132.0 * m.scale)
    }
}

pub(super) fn action_caption(action: &ActionOffer) -> String {
    let (inner, _) = split_labeled_icon(action.icon.as_deref());
    if let Some(cap) = custom_text_caption(inner) {
        return cap;
    }
    match inner {
        Some("upper") => "AB".into(),
        Some("lower") => "ab".into(),
        _ => action.title.clone(),
    }
}

pub fn action_width_for(action: &ActionOffer, m: BarMetrics) -> f32 {
    let cap = action_caption(action);
    item_width_for(action.icon.as_deref(), &cap, m)
}

pub fn action_width(action: &ActionOffer) -> f32 {
    action_width_for(action, BarMetrics::default())
}

pub fn bar_width_for(items: &[ActionOffer], m: BarMetrics) -> f32 {
    items.iter().fold(6.0, |w, a| {
        w + action_width_for(a, m) + if a.separator { 5.0 } else { 0.0 }
    })
}

pub fn bar_width(items: &[ActionOffer]) -> f32 {
    bar_width_for(items, BarMetrics::default())
}

/// Returns `(offset_x, width)` of button `idx` inside the main pill.
pub fn button_x_range_for(items: &[ActionOffer], idx: usize, m: BarMetrics) -> (f32, f32) {
    let mut x = 3.0_f32; // 1px border + 2px px
    for (i, a) in items.iter().enumerate() {
        if a.separator {
            x += 5.0;
        }
        let w = action_width_for(a, m);
        if i == idx {
            return (x, w);
        }
        x += w;
    }
    (3.0, m.icon_btn_w)
}

pub fn button_x_range(items: &[ActionOffer], idx: usize) -> (f32, f32) {
    button_x_range_for(items, idx, BarMetrics::default())
}

pub(super) fn menu_entry_caption(entry: &MenuEntry) -> String {
    let (inner, _) = split_labeled_icon(entry.icon.as_deref());
    if let Some(cap) = custom_text_caption(inner) {
        return cap;
    }
    match inner {
        Some("upper") => "AB".into(),
        Some("lower") => "ab".into(),
        _ => entry.title.clone(),
    }
}

pub fn menu_entry_width_for(entry: &MenuEntry, m: BarMetrics) -> f32 {
    let cap = menu_entry_caption(entry);
    item_width_for(entry.icon.as_deref(), &cap, m)
}

pub fn menu_entry_width(entry: &MenuEntry) -> f32 {
    menu_entry_width_for(entry, BarMetrics::default())
}

pub fn menu_bar_width_for(items: &[MenuEntry], m: BarMetrics) -> f32 {
    items.iter().fold(6.0, |w, a| {
        w + menu_entry_width_for(a, m) + if a.separator { 5.0 } else { 0.0 }
    })
}

pub fn menu_bar_width(items: &[MenuEntry]) -> f32 {
    menu_bar_width_for(items, BarMetrics::default())
}

/// Returns `(offset_x, width)` of entry `idx` inside a horizontal dropdown pill.
pub fn menu_entry_x_range_for(items: &[MenuEntry], idx: usize, m: BarMetrics) -> (f32, f32) {
    let mut x = 3.0_f32; // 1px border + 2px px
    for (i, a) in items.iter().enumerate() {
        if a.separator {
            x += 5.0;
        }
        let w = menu_entry_width_for(a, m);
        if i == idx {
            return (x, w);
        }
        x += w;
    }
    (3.0, m.icon_btn_w)
}

pub fn menu_entry_x_range(items: &[MenuEntry], idx: usize) -> (f32, f32) {
    menu_entry_x_range_for(items, idx, BarMetrics::default())
}

pub fn dropdown_size_for(items: &[MenuEntry], m: BarMetrics) -> (f32, f32) {
    (menu_bar_width_for(items, m), m.bar_h)
}

pub fn dropdown_size(items: &[MenuEntry]) -> (f32, f32) {
    dropdown_size_for(items, BarMetrics::default())
}

pub const VERTICAL_MENU_MAX_H: f32 = 360.0;

pub fn vertical_row_height_for(m: BarMetrics) -> f32 {
    (30.0 * m.scale).round()
}

pub fn vertical_menu_width_for(items: &[MenuEntry], m: BarMetrics) -> f32 {
    let any_children = items.iter().any(|e| !e.children.is_empty());
    let chevron_w = if any_children { 16.0 * m.scale } else { 0.0 };
    let max_text_w = items
        .iter()
        .map(|e| {
            let label = if e.title.trim().is_empty() {
                menu_entry_caption(e)
            } else {
                e.title.clone()
            };
            estimate_text_width(&label, m)
        })
        .fold(0.0_f32, f32::max);
    let raw = 24.0 * m.scale + 20.0 * m.scale + 8.0 * m.scale + max_text_w + chevron_w;
    raw.round().clamp(156.0 * m.scale, 248.0 * m.scale)
}

pub fn vertical_menu_content_height_for(items: &[MenuEntry], m: BarMetrics) -> f32 {
    let row_h = vertical_row_height_for(m);
    let sep_count = items
        .iter()
        .enumerate()
        .filter(|(i, e)| *i > 0 && e.separator)
        .count();
    10.0 + items.len() as f32 * row_h + sep_count as f32 * 7.0
}

pub fn vertical_menu_height_for(items: &[MenuEntry], m: BarMetrics) -> f32 {
    vertical_menu_content_height_for(items, m).min((VERTICAL_MENU_MAX_H * m.scale).round())
}

pub fn vertical_entry_y_offset_for(items: &[MenuEntry], idx: usize, m: BarMetrics) -> f32 {
    let row_h = vertical_row_height_for(m);
    let mut y = 5.0_f32;
    for (i, a) in items.iter().enumerate() {
        if i > 0 && a.separator {
            y += 7.0;
        }
        if i == idx {
            return y;
        }
        y += row_h;
    }
    5.0
}

#[derive(Debug, Clone, PartialEq)]
pub struct DropdownPanelRect {
    pub level: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub opens_upward: bool,
    pub vertical: bool,
    pub opens_left: bool,
    pub bridge: (f32, f32, f32, f32),
    pub items: Vec<MenuEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OverlayLayout {
    pub win_x: f32,
    pub win_y: f32,
    pub win_w: f32,
    pub win_h: f32,
    pub pill_x: f32,
    pub pill_y: f32,
    pub pill_w: f32,
    pub panels: Vec<DropdownPanelRect>,
    pub visual_aabb: [f32; 4],
}

const MAX_SUBMENU_DEPTH: usize = 4;

fn max_submenu_depth(entries: &[MenuEntry], cap: usize) -> usize {
    if entries.is_empty() || cap == 0 {
        return 0;
    }
    let child_max = entries
        .iter()
        .map(|e| max_submenu_depth(&e.children, cap - 1))
        .max()
        .unwrap_or(0);
    1 + child_max
}

fn level1_items(state: &ActionBarState, top_idx: usize) -> Vec<MenuEntry> {
    state
        .labels
        .get(top_idx)
        .map(|a| a.submenu.clone())
        .unwrap_or_default()
}

/// Computes exact screen coordinates for the stationary main pill and all open
/// PopClip-style horizontal dropdown pill bars stacked downward (auto-flipping
/// upward against `work_area`).
pub fn compute_overlay_layout_for(
    state: &ActionBarState,
    open_path: &[usize],
    bar_size: u8,
) -> OverlayLayout {
    compute_overlay_layout_scaled(state, open_path, bar_size, 1.0)
}

pub fn compute_overlay_layout_scaled(
    state: &ActionBarState,
    open_path: &[usize],
    bar_size: u8,
    ui_scale: f32,
) -> OverlayLayout {
    compute_overlay_layout_with_submenu(state, open_path, bar_size, ui_scale, false)
}

pub fn compute_overlay_layout_with_submenu(
    state: &ActionBarState,
    open_path: &[usize],
    bar_size: u8,
    ui_scale: f32,
    vertical_submenu: bool,
) -> OverlayLayout {
    let m = BarMetrics::for_size_scaled(bar_size, ui_scale);
    let pill_w = bar_width_for(&state.labels, m);
    let mut pill_left = (state.x - f64::from(pill_w) / 2.0).round() as f32;
    let mut min_left = (state.x - f64::from(CONFIRM_PILL_MIN_WIDTH) / 2.0).round() as f32;
    let clamp_x = |x: f32, w: f32, wl: f32, wr: f32| -> f32 {
        let min_b = wl + SCREEN_MARGIN;
        let max_b = (wr - SCREEN_MARGIN - w).max(min_b);
        x.clamp(min_b, max_b)
    };
    let clamp_y = |y: f32, h: f32, wt: f32, wb: f32| -> f32 {
        let min_b = wt + SCREEN_MARGIN;
        let max_b = (wb - SCREEN_MARGIN - h).max(min_b);
        y.clamp(min_b, max_b)
    };
    if let Some([wl, _wt, wr, _wb]) = state.work_area {
        pill_left = clamp_x(pill_left, pill_w, wl, wr);
        min_left = clamp_x(min_left, CONFIRM_PILL_MIN_WIDTH, wl, wr);
    }
    let pill_top = state.y.round() as f32;
    let pill_right = pill_left + pill_w;
    let pill_bottom = pill_top + m.bar_h;

    let min_right = min_left + CONFIRM_PILL_MIN_WIDTH;

    let mut min_x = pill_left.min(min_left);
    let mut max_x = pill_right.max(min_right);
    let mut min_y = pill_top;
    let mut max_y = pill_bottom;

    let mut panels: Vec<DropdownPanelRect> = Vec::new();
    let mut planned_depth = 0usize;
    let mut stack_upward = false;
    if let Some(&top_idx) = open_path.first() {
        let mut chain: Vec<(usize, Vec<MenuEntry>)> = Vec::new();
        let lvl0 = level1_items(state, top_idx);
        if !lvl0.is_empty() {
            chain.push((top_idx, lvl0));
            for &child_idx in open_path.iter().skip(1).take(3) {
                let Some(parent_entry) = chain.last().and_then(|(_, items)| items.get(child_idx))
                else {
                    break;
                };
                if parent_entry.children.is_empty() {
                    break;
                }
                chain.push((child_idx, parent_entry.children.clone()));
            }
        }

        if !chain.is_empty() {
            if vertical_submenu {
                let row_h = vertical_row_height_for(m);
                let min_panel_h = row_h + 10.0;
                let (first_idx, first_items) = chain[0].clone();
                let mut drop_w = vertical_menu_width_for(&first_items, m);
                let mut drop_h = vertical_menu_height_for(&first_items, m);
                let (btn_off_x, btn_w) = button_x_range_for(&state.labels, first_idx, m);
                stack_upward = match state.work_area {
                    Some([_wl, wt, _wr, wb]) => {
                        let space_below = (wb - SCREEN_MARGIN) - pill_bottom;
                        let space_above = pill_top - (wt + SCREEN_MARGIN);
                        if space_below >= drop_h + DROP_GAP {
                            false
                        } else if space_above >= drop_h + DROP_GAP {
                            true
                        } else {
                            space_above > space_below
                        }
                    }
                    None => state.place == BarPlace::Above,
                };
                if let Some([wl, wt, wr, wb]) = state.work_area {
                    let max_work_w = (wr - wl - SCREEN_MARGIN * 2.0).max(120.0);
                    let max_work_h = (wb - wt - SCREEN_MARGIN * 2.0).max(min_panel_h);
                    drop_w = drop_w.min(max_work_w);
                    let space_below = (wb - SCREEN_MARGIN) - pill_bottom;
                    let space_above = pill_top - (wt + SCREEN_MARGIN);
                    let avail_side = (if stack_upward {
                        space_above
                    } else {
                        space_below
                    } - DROP_GAP)
                        .floor();
                    if avail_side >= min_panel_h {
                        drop_h = drop_h.min(avail_side);
                    }
                    drop_h = drop_h.min(max_work_h);
                }
                let mut drop_x = (pill_left + btn_off_x - 3.0).round();
                if let Some([wl, _wt, wr, _wb]) = state.work_area {
                    drop_x = clamp_x(drop_x, drop_w, wl, wr);
                }
                let mut drop_y = if stack_upward {
                    (pill_top - DROP_GAP - drop_h).round()
                } else {
                    (pill_bottom + DROP_GAP).round()
                };
                if let Some([_wl, wt, _wr, wb]) = state.work_area {
                    drop_y = clamp_y(drop_y, drop_h, wt, wb);
                }
                let bx = drop_x.max(pill_left);
                let bw = ((drop_x + drop_w).min(pill_right) - bx).max(btn_w);
                let bridge = if stack_upward {
                    (bx, drop_y + drop_h - 1.0, bw, DROP_GAP + 2.0)
                } else {
                    (bx, pill_bottom - 1.0, bw, DROP_GAP + 2.0)
                };
                min_x = min_x.min(drop_x);
                max_x = max_x.max(drop_x + drop_w);
                min_y = min_y.min(drop_y);
                max_y = max_y.max(drop_y + drop_h);
                panels.push(DropdownPanelRect {
                    level: 0,
                    x: drop_x,
                    y: drop_y,
                    w: drop_w,
                    h: drop_h,
                    opens_upward: stack_upward,
                    vertical: true,
                    opens_left: false,
                    bridge,
                    items: first_items,
                });

                for (child_idx, child_items) in chain.into_iter().skip(1) {
                    let Some(parent) = panels.last() else {
                        break;
                    };
                    let mut cw = vertical_menu_width_for(&child_items, m);
                    let mut ch = vertical_menu_height_for(&child_items, m);
                    if let Some([wl, wt, wr, wb]) = state.work_area {
                        let max_work_w = (wr - wl - SCREEN_MARGIN * 2.0).max(120.0);
                        let max_work_h = (wb - wt - SCREEN_MARGIN * 2.0).max(min_panel_h);
                        cw = cw.min(max_work_w);
                        ch = ch.min(max_work_h);
                    }
                    let row_y_off = vertical_entry_y_offset_for(&parent.items, child_idx, m)
                        .min((parent.h - row_h - 4.0).max(0.0));
                    let right_x = (parent.x + parent.w + DROP_GAP).round();
                    let left_x = (parent.x - DROP_GAP - cw).round();
                    let opens_left = match state.work_area {
                        Some([wl, _wt, wr, _wb]) => {
                            let fits_right = right_x + cw <= wr - SCREEN_MARGIN;
                            let fits_left = left_x >= wl + SCREEN_MARGIN;
                            if parent.opens_left {
                                fits_left || !fits_right
                            } else if fits_right {
                                false
                            } else if fits_left {
                                true
                            } else {
                                (parent.x - (wl + SCREEN_MARGIN))
                                    > ((wr - SCREEN_MARGIN) - (parent.x + parent.w))
                            }
                        }
                        None => parent.opens_left,
                    };
                    let mut cx = if opens_left { left_x } else { right_x };
                    if let Some([wl, _wt, wr, _wb]) = state.work_area {
                        cx = clamp_x(cx, cw, wl, wr);
                    }
                    let mut cy = (parent.y + row_y_off - 5.0).round();
                    if let Some([_wl, wt, _wr, wb]) = state.work_area {
                        cy = clamp_y(cy, ch, wt, wb);
                    }
                    let b_top = cy.max(parent.y);
                    let b_bottom = (cy + ch).min(parent.y + parent.h);
                    let bh = (b_bottom - b_top).max(row_h);
                    let bx = if opens_left {
                        cx + cw - 1.0
                    } else {
                        parent.x + parent.w - 1.0
                    };
                    let bridge = (bx, b_top, DROP_GAP + 2.0, bh);
                    min_x = min_x.min(cx);
                    max_x = max_x.max(cx + cw);
                    min_y = min_y.min(cy);
                    max_y = max_y.max(cy + ch);
                    panels.push(DropdownPanelRect {
                        level: panels.len(),
                        x: cx,
                        y: cy,
                        w: cw,
                        h: ch,
                        opens_upward: false,
                        vertical: true,
                        opens_left,
                        bridge,
                        items: child_items,
                    });
                }
            } else {
                // Choose a single coherent vertical direction for the entire active top-level submenu
                // tree (using its max nested depth) so opening/closing deeper folders never flips
                // parent bars across the main toolbar.
                planned_depth = max_submenu_depth(&chain[0].1, MAX_SUBMENU_DEPTH).max(chain.len());
                let total_stack_h = planned_depth as f32 * (DROP_GAP + m.bar_h);
                stack_upward = match state.work_area {
                    Some([_wl, wt, _wr, wb]) => {
                        let space_below = (wb - SCREEN_MARGIN) - pill_bottom;
                        let space_above = pill_top - (wt + SCREEN_MARGIN);
                        if space_below >= total_stack_h {
                            false
                        } else if space_above >= total_stack_h {
                            true
                        } else {
                            space_above > space_below
                        }
                    }
                    None => state.place == BarPlace::Above,
                };

                let (first_idx, first_items) = chain[0].clone();
                let (drop_w, drop_h) = dropdown_size_for(&first_items, m);
                let (btn_off_x, btn_w) = button_x_range_for(&state.labels, first_idx, m);
                // Left-align dropdown with the triggering button (offset 3px for 1px border + 2px padding);
                // only shift left when the right edge of the work area lacks space.
                let mut drop_x = (pill_left + btn_off_x - 3.0).round();
                if let Some([wl, _wt, wr, _wb]) = state.work_area {
                    drop_x = clamp_x(drop_x, drop_w, wl, wr);
                }
                let mut drop_y = if stack_upward {
                    (pill_top - DROP_GAP - drop_h).round()
                } else {
                    (pill_bottom + DROP_GAP).round()
                };
                if let Some([_wl, wt, _wr, wb]) = state.work_area {
                    drop_y = clamp_y(drop_y, drop_h, wt, wb);
                }
                let bx = drop_x.max(pill_left);
                let bw = ((drop_x + drop_w).min(pill_right) - bx).max(btn_w);
                let bridge = if stack_upward {
                    (bx, drop_y + drop_h - 1.0, bw, DROP_GAP + 2.0)
                } else {
                    (bx, pill_bottom - 1.0, bw, DROP_GAP + 2.0)
                };
                min_x = min_x.min(drop_x);
                max_x = max_x.max(drop_x + drop_w);
                min_y = min_y.min(drop_y);
                max_y = max_y.max(drop_y + drop_h);
                panels.push(DropdownPanelRect {
                    level: 0,
                    x: drop_x,
                    y: drop_y,
                    w: drop_w,
                    h: drop_h,
                    opens_upward: stack_upward,
                    vertical: false,
                    opens_left: false,
                    bridge,
                    items: first_items,
                });

                // Deeper cascades (levels 1..=3): horizontal pill bars continuing monotonically.
                for (child_idx, child_items) in chain.into_iter().skip(1) {
                    let Some(parent) = panels.last() else {
                        break;
                    };
                    let (cw, ch) = dropdown_size_for(&child_items, m);
                    let (c_off_x, c_btn_w) = menu_entry_x_range_for(&parent.items, child_idx, m);
                    // Left-align nested dropdown with its parent folder button (shift left only near right edge).
                    let mut cx = (parent.x + c_off_x - 3.0).round();
                    if let Some([wl, _wt, wr, _wb]) = state.work_area {
                        cx = clamp_x(cx, cw, wl, wr);
                    }
                    let mut cy = if stack_upward {
                        (parent.y - DROP_GAP - ch).round()
                    } else {
                        (parent.y + parent.h + DROP_GAP).round()
                    };
                    if let Some([_wl, wt, _wr, wb]) = state.work_area {
                        cy = clamp_y(cy, ch, wt, wb);
                    }
                    let p_right = parent.x + parent.w;
                    let cbx = cx.max(parent.x);
                    let cbw = ((cx + cw).min(p_right) - cbx).max(c_btn_w);
                    let bridge = if stack_upward {
                        (cbx, cy + ch - 1.0, cbw, DROP_GAP + 2.0)
                    } else {
                        (cbx, parent.y + parent.h - 1.0, cbw, DROP_GAP + 2.0)
                    };
                    min_x = min_x.min(cx);
                    max_x = max_x.max(cx + cw);
                    min_y = min_y.min(cy);
                    max_y = max_y.max(cy + ch);
                    panels.push(DropdownPanelRect {
                        level: panels.len(),
                        x: cx,
                        y: cy,
                        w: cw,
                        h: ch,
                        opens_upward: stack_upward,
                        vertical: false,
                        opens_left: false,
                        bridge,
                        items: child_items,
                    });
                }
            }
        }
    }

    let vis_min_y = min_y;
    let mut win_min_y = min_y;
    if !vertical_submenu
        && stack_upward
        && !panels.is_empty()
        && planned_depth > panels.len()
        && let Some([_wl, wt, _wr, wb]) = state.work_area
    {
        // Reserve transparent headroom for the full upward cascade so win_y/win_h/pill_y
        // stay identical when expanding or collapsing deeper folders (no SetWindowPos jump).
        let mut reserved_top = panels.last().map_or(pill_top, |p| p.y);
        for _ in panels.len()..planned_depth {
            reserved_top = clamp_y(reserved_top - DROP_GAP - m.bar_h, m.bar_h, wt, wb).round();
        }
        win_min_y = win_min_y.min(reserved_top);
    }

    let win_x = (min_x - BAR_PAD_X).round();
    let win_y = (win_min_y - BAR_PAD_TOP).round();
    let win_w = (max_x - min_x + BAR_PAD_X * 2.0).ceil();
    let win_h = (max_y - win_min_y + BAR_PAD_TOP + BAR_PAD_BOTTOM).ceil();
    let vis_win_y = (vis_min_y - BAR_PAD_TOP).round();
    let vis_win_h = (max_y - vis_min_y + BAR_PAD_TOP + BAR_PAD_BOTTOM).ceil();
    let visual_aabb = [
        win_x + BAR_PAD_X,
        vis_win_y + BAR_PAD_TOP,
        win_x + win_w - BAR_PAD_X,
        vis_win_y + vis_win_h - BAR_PAD_BOTTOM,
    ];
    OverlayLayout {
        win_x,
        win_y,
        win_w,
        win_h,
        pill_x: pill_left - win_x,
        pill_y: pill_top - win_y,
        pill_w,
        panels,
        visual_aabb,
    }
}

pub fn compute_overlay_layout(state: &ActionBarState, open_path: &[usize]) -> OverlayLayout {
    compute_overlay_layout_for(state, open_path, 1)
}

/// Minimum overlay window width (unscaled DIP) while the loading pill is visible.
pub const LOADING_PILL_MIN_WIN_W: f32 = 220.0;

/// Computes centered overlay bounds for the compact loading pill, guaranteeing enough
/// horizontal room for the spinner, truncated action label, and cancel button.
pub fn loading_pill_window_bounds(
    state: &ActionBarState,
    bar_size: u8,
    ui_scale: f32,
) -> (f32, f32, f32, f32) {
    let layout = compute_overlay_layout_scaled(state, &[], bar_size, ui_scale);
    let min_w = (LOADING_PILL_MIN_WIN_W * ui_scale).ceil();
    if layout.win_w >= min_w {
        return (layout.win_x, layout.win_y, layout.win_w, layout.win_h);
    }
    let mut win_x = (state.x - f64::from(min_w) * 0.5).round() as f32;
    if let Some([wl, _wt, wr, _wb]) = state.work_area {
        win_x = win_x.clamp(wl, (wr - min_w).max(wl));
    }
    (win_x, layout.win_y, min_w, layout.win_h)
}

fn find_in_entries(entries: &[MenuEntry], id: u32) -> Option<(String, Option<String>, bool)> {
    for e in entries {
        if e.id == id {
            return Some((e.title.clone(), e.icon.clone(), e.deferred_wait));
        }
        if let Some(found) = find_in_entries(&e.children, id) {
            return Some(found);
        }
    }
    None
}

/// Resolves `(title, icon, deferred_wait)` for any top-level button or nested/dynamic menu entry.
pub fn find_menu_action(state: &ActionBarState, id: u32) -> Option<(String, Option<String>, bool)> {
    if let Some(top) = state.labels.get(id as usize)
        && (!top.has_submenu || top.primary_action)
    {
        return Some((top.title.clone(), top.icon.clone(), top.deferred_wait));
    }
    for top in &state.labels {
        if let Some(found) = find_in_entries(&top.submenu, id) {
            return Some(found);
        }
    }
    None
}

/// Returns the maximum safe toolbar width inside `work_area` after screen margins.
pub fn work_area_max_bar_width(work_area: Option<[f32; 4]>) -> Option<f32> {
    work_area.map(|[wl, _, wr, _]| (wr - wl - 2.0 * SCREEN_MARGIN).max(160.0))
}

fn chunk_overflow_entries(
    entries: Vec<MenuEntry>,
    max_width: f32,
    metrics: BarMetrics,
    depth: usize,
    more_label: &str,
) -> Vec<MenuEntry> {
    if depth >= 2 || entries.len() <= 2 || menu_bar_width_for(&entries, metrics) <= max_width {
        return entries;
    }
    let more_w = metrics.icon_btn_w;
    let mut keep = entries.len() - 1;
    while keep > 1 && menu_bar_width_for(&entries[..keep], metrics) + more_w > max_width {
        keep -= 1;
    }
    let mut head = entries[..keep].to_vec();
    let mut tail = entries[keep..].to_vec();
    if let Some(first) = tail.first_mut() {
        first.separator = false;
    }
    let nested = chunk_overflow_entries(tail, max_width, metrics, depth + 1, more_label);
    head.push(MenuEntry {
        id: u32::MAX,
        title: more_label.to_owned(),
        icon: Some("more-horizontal".to_owned()),
        separator: false,
        deferred_wait: false,
        primary_action: false,
        children: nested,
    });
    head
}

/// Pure overflow folding helper accepting an explicit localized label for `...`.
pub fn collapse_overflow_actions_with_label(
    labels: &[ActionOffer],
    max_items: u32,
    max_width: Option<f32>,
    metrics: BarMetrics,
    more_label: &str,
) -> Vec<ActionOffer> {
    if labels.len() <= 1 {
        return labels.to_vec();
    }
    let exceeds_count = max_items > 0 && labels.len() > max_items as usize;
    let exceeds_width = max_width.is_some_and(|mw| bar_width_for(labels, metrics) > mw);
    if !exceeds_count && !exceeds_width {
        return labels.to_vec();
    }
    let mut keep = if max_items > 0 {
        (max_items as usize).saturating_sub(1).min(labels.len() - 1)
    } else {
        labels.len() - 1
    };
    if let Some(mw) = max_width {
        while keep > 1 && bar_width_for(&labels[..keep], metrics) + metrics.icon_btn_w > mw {
            keep -= 1;
        }
    }
    keep = keep.max(1);

    let overflow_entries: Vec<MenuEntry> = labels[keep..]
        .iter()
        .enumerate()
        .map(|(rel_idx, offer)| MenuEntry {
            id: (keep + rel_idx) as u32,
            title: offer.title.clone(),
            icon: offer.icon.clone(),
            separator: rel_idx > 0 && offer.separator,
            deferred_wait: offer.deferred_wait,
            primary_action: offer.primary_action,
            children: offer.submenu.clone(),
        })
        .collect();
    let submenu = if let Some(mw) = max_width {
        chunk_overflow_entries(overflow_entries, mw, metrics, 0, more_label)
    } else {
        overflow_entries
    };

    let mut out = labels[..keep].to_vec();
    out.push(ActionOffer {
        title: more_label.to_owned(),
        icon: Some("more-horizontal".to_owned()),
        separator: false,
        deferred_wait: false,
        has_submenu: true,
        primary_action: false,
        submenu,
    });
    out
}

/// Folds overflowing toolbar items into a trailing `...` horizontal submenu when
/// `max_items` or `max_width` is exceeded, preserving original action IDs.
pub fn collapse_overflow_actions(
    labels: &[ActionOffer],
    max_items: u32,
    max_width: Option<f32>,
    metrics: BarMetrics,
) -> Vec<ActionOffer> {
    collapse_overflow_actions_with_label(
        labels,
        max_items,
        max_width,
        metrics,
        &crate::i18n::t("More"),
    )
}

pub fn confirm_label_for(action: Option<&ActionOffer>) -> String {
    let Some(action) = action else {
        return t("Done");
    };
    let icon = action.icon.as_deref().unwrap_or("").to_ascii_lowercase();
    let title_low = action.title.trim().to_ascii_lowercase();
    if icon == "copy" || title_low == "复制" || title_low == "copy" {
        return t("Copied");
    }
    if icon == "cut" || icon == "scissors" || title_low == "剪切" || title_low == "cut" {
        return t("Cut");
    }
    if icon == "paste" || title_low == "粘贴" || title_low == "paste" {
        return t("Pasted");
    }
    if icon == "search" || title_low == "搜索" || title_low == "search" {
        return t("Searched");
    }
    if icon == "link" || title_low == "打开链接" || title_low == "open link" {
        return t("Opened");
    }
    if icon == "mail" || title_low == "发邮件" || title_low == "send email" {
        return t("Composing");
    }
    if icon == "upper" || title_low == "大写" || title_low == "uppercase" {
        return t("Uppercased");
    }
    if icon == "lower" || title_low == "小写" || title_low == "lowercase" {
        return t("Lowercased");
    }
    if icon == "translate"
        || icon == "st"
        || action.title.contains("翻译")
        || title_low.contains("translate")
    {
        return t("Translating");
    }
    t("Done")
}

pub fn loading_label_for(action: Option<&ActionOffer>) -> String {
    let Some(action) = action else {
        return t("Working…");
    };
    let icon = action.icon.as_deref().unwrap_or("").to_ascii_lowercase();
    let title_low = action.title.trim().to_ascii_lowercase();
    if icon == "translate"
        || icon == "st"
        || action.title.contains("翻译")
        || title_low.contains("translate")
    {
        return t("Translating…");
    }
    if icon == "search" || action.title.contains("搜索") || title_low.contains("search") {
        return t("Searching…");
    }
    let trimmed = action.title.trim().trim_end_matches(['…', '.']).trim();
    if !trimmed.is_empty() && trimmed.chars().count() <= 10 {
        return if english() {
            format!("{trimmed}…")
        } else {
            format!("{trimmed}中…")
        };
    }
    t("Working…")
}
