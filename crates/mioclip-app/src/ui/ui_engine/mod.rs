//! Native NSH keyed-reconciliation renderer for MioClip's declarative UI engine.
//!
//! Bridges the pure-Rust `UiSession`/`UiModel` (`mioclip_exec::ui`) to per-node
//! NSH Signals and keyed `each()` containers so structural updates preserve focus,
//! text selection, IME composition, and scroll offsets across unchanged siblings.

mod containers;
mod controls;
mod display;
mod interaction;
mod store;
mod style;

use std::rc::Rc;

use mioclip_exec::ui::{NodeKey, UiDoc, UiEventPayload, UiNode, ViewId, WindowId};
use nsh_core::prelude::*;

use crate::ui::surface::text_primary;

pub use store::UiSessionHandle;
pub(crate) use style::render_icon_or_svg;

/// Host callbacks wired by the transient selection bar or a detached floating window.
#[derive(Clone)]
pub struct UiCallbacks {
    pub on_copy: Rc<dyn Fn(String)>,
    pub on_paste: Rc<dyn Fn(String)>,
    pub on_speak: Rc<dyn Fn(String, Option<String>)>,
    pub on_audio: Rc<dyn Fn(String)>,
    pub on_open_url: Rc<dyn Fn(String)>,
    pub on_open_settings: Rc<dyn Fn()>,
    pub on_detach: Rc<dyn Fn()>,
    pub on_pin: Rc<dyn Fn()>,
    pub on_close: Rc<dyn Fn()>,
    pub on_event: Rc<dyn Fn(UiEventPayload)>,
    /// View-scoped callback receiving `(view_id, generation, source_key, payload)`.
    pub on_event_for_view: Rc<dyn Fn(ViewId, u64, Option<String>, UiEventPayload)>,
}

impl Default for UiCallbacks {
    fn default() -> Self {
        Self {
            on_copy: Rc::new(|_| {}),
            on_paste: Rc::new(|_| {}),
            on_speak: Rc::new(|_, _| {}),
            on_audio: Rc::new(|_| {}),
            on_open_url: Rc::new(|_| {}),
            on_open_settings: Rc::new(|| {}),
            on_detach: Rc::new(|| {}),
            on_pin: Rc::new(|| {}),
            on_close: Rc::new(|| {}),
            on_event: Rc::new(|_| {}),
            on_event_for_view: Rc::new(|_, _, _, _| {}),
        }
    }
}

pub(crate) fn render_node_by_key(
    key: NodeKey,
    ctx: &interaction::ViewCtx,
    in_row: bool,
    active_list_sig: Option<Signal<Option<NodeKey>>>,
) -> View {
    let Some(node) = ctx
        .session
        .node_sig(ctx.view_id, key)
        .and_then(|s| s.try_get())
    else {
        return view();
    };
    match &node {
        UiNode::Row { .. }
        | UiNode::Col { .. }
        | UiNode::Canvas { .. }
        | UiNode::Scroll { .. }
        | UiNode::Group { .. }
        | UiNode::Tabs { .. } => containers::render_container_node(key, &node, ctx, in_row),
        UiNode::ListItem { .. }
        | UiNode::Text { .. }
        | UiNode::Markdown { .. }
        | UiNode::Icon { .. }
        | UiNode::Image { .. }
        | UiNode::Progress { .. }
        | UiNode::Divider { .. }
        | UiNode::Spacer { .. } => {
            display::render_display_node(key, &node, ctx, in_row, active_list_sig)
        }
        UiNode::Button { .. }
        | UiNode::Menu { .. }
        | UiNode::Select { .. }
        | UiNode::Toggle { .. }
        | UiNode::Input { .. } => controls::render_control_node(key, &node, ctx, in_row),
        UiNode::Unknown => view(),
    }
}

#[derive(Clone, Copy, Debug)]
enum UiHeightMode {
    Unbounded,
    MaxHeight(f32),
    FillParent,
}

fn render_single_view(
    session: UiSessionHandle,
    view_id: ViewId,
    source_fallback: String,
    pinned: bool,
    height_mode: UiHeightMode,
    cbs: UiCallbacks,
) -> View {
    let Some((header_sig, blocks_sig, footer_sig, meta_sig, _state_sig, _form_rev_sig)) =
        session.root_signals(view_id)
    else {
        return view();
    };

    let ctx = interaction::ViewCtx {
        session: session.clone(),
        view_id,
        source_text: source_fallback,
        pinned,
        cbs,
    };

    // Host-managed per-view timers: run strictly while this view is on top and alive.
    let timers_sig = computed(move || meta_sig.get().timers);
    let sess_timer = session.clone();
    let cbs_timer = ctx.cbs.clone();
    let src_timer = ctx.source_text.clone();
    effect(move || {
        let is_top = sess_timer.top_view_id_sig.get() == view_id;
        let timers = timers_sig.get();
        if !is_top || timers.is_empty() {
            return;
        }
        for spec in timers {
            if !spec.enabled {
                continue;
            }
            let tid = spec.id.clone();
            let interval = std::time::Duration::from_millis(spec.interval_ms);
            let action_name = spec.action.clone().unwrap_or_else(|| spec.id.clone());
            let extra_data = spec.payload.clone();
            let s_t = sess_timer.clone();
            let c_t = cbs_timer.clone();
            let txt_t = src_timer.clone();
            spawn(async move {
                let mut tick: u64 = 0;
                loop {
                    timer(interval).await;
                    tick = tick.wrapping_add(1);
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    let ev = UiEventPayload {
                        event: "timer".to_owned(),
                        component: "timer".to_owned(),
                        id: tid.clone(),
                        action: Some(action_name.clone()),
                        payload: Some(serde_json::json!({
                            "tick": tick,
                            "timestamp": now_ms,
                            "data": extra_data,
                        })),
                        value: None,
                        values: s_t.form_values_snapshot(view_id),
                        state: s_t.view_state_snapshot(view_id),
                        text: txt_t.clone(),
                        window_pinned: pinned,
                    };
                    let view_gen = s_t.view_generation(view_id);
                    (c_t.on_event_for_view)(view_id, view_gen, Some(format!("timer:{tid}")), ev);
                }
            });
        }
    });

    let has_src = computed(move || {
        meta_sig
            .get()
            .source
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    });
    let has_header = computed(move || header_sig.get().is_some());
    let has_footer = computed(move || footer_sig.get().is_some());

    let ctx_hdr = ctx.clone();
    let ctx_blk = ctx.clone();
    let ctx_ftr = ctx.clone();

    let build_blocks_view = move |c: interaction::ViewCtx| {
        view()
            .w_full()
            .min_w(px(0.0))
            .gap(px(8.0))
            .pb(px(4.0))
            .child(each(
                blocks_sig,
                |k| *k,
                move |k_sig, _idx_sig| render_node_by_key(k_sig.get_untracked(), &c, false, None),
            ))
    };

    let sess_flex = session.clone();
    let blocks_el: AnyElement = match height_mode {
        UiHeightMode::MaxHeight(_) => scroll()
            .test_id("card-blocks-scroll")
            .w_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex_shrink_1()
            .child(build_blocks_view(ctx_blk))
            .into_element(),
        UiHeightMode::FillParent => {
            let has_flex_block = computed(move || {
                let meta = meta_sig.get();
                let keys = blocks_sig.get();
                keys.iter().any(|&k| {
                    sess_flex.node_sig(view_id, k).is_some_and(|ns| {
                        let node = ns.get();
                        if node.visibility() == mioclip_exec::ui::NodeVisibility::Collapse {
                            return false;
                        }
                        node.common()
                            .and_then(|c| style::resolve_node_style(&meta, &c.style))
                            .and_then(|s| s.flex)
                            .is_some_and(|f| f >= 1.0)
                    })
                })
            });
            dynamic(move || {
                let inner_blocks = build_blocks_view(ctx_blk.clone());
                if has_flex_block.get() {
                    inner_blocks
                        .test_id("card-blocks-flex")
                        .min_h(px(0.0))
                        .flex_1()
                        .into_element()
                } else {
                    scroll()
                        .test_id("card-blocks-scroll")
                        .w_full()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .flex_1()
                        .child(inner_blocks)
                        .into_element()
                }
            })
        }
        UiHeightMode::Unbounded => build_blocks_view(ctx_blk).into_element(),
    };

    let mut page = view()
        .w_full()
        .min_w(px(0.0))
        .gap(px(8.0))
        .style_with(move |s| {
            if session.top_view_id_sig.get() == view_id {
                s
            } else {
                s.hidden()
            }
        })
        .child(when(
            move || has_src.get(),
            move || {
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_shrink_0()
                    .px(px(2.0))
                    .child(dynamic(move || {
                        let Some(src) = meta_sig.get().source.filter(|s| !s.trim().is_empty())
                        else {
                            return view().into_element();
                        };
                        text(SharedString::from(src))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_primary)
                            .number_of_lines(2)
                            .into_element()
                    }))
            },
        ))
        .child(when(
            move || has_header.get(),
            move || {
                let c_h = ctx_hdr.clone();
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_shrink_0()
                    .child(dynamic(move || {
                        let Some(hk) = header_sig.get() else {
                            return view().into_element();
                        };
                        render_node_by_key(hk, &c_h, false, None).into_element()
                    }))
            },
        ))
        .child(blocks_el)
        .child(when(
            move || has_footer.get(),
            move || {
                let c_f = ctx_ftr.clone();
                view()
                    .w_full()
                    .min_w(px(0.0))
                    .flex_shrink_0()
                    .child(dynamic(move || {
                        let Some(fk) = footer_sig.get() else {
                            return view().into_element();
                        };
                        render_node_by_key(fk, &c_f, false, None).into_element()
                    }))
            },
        ));
    match height_mode {
        UiHeightMode::MaxHeight(mh) => {
            page = page.flex_shrink_1().min_h(px(0.0)).max_h(px(mh));
        }
        UiHeightMode::FillParent => {
            page = page.flex_1().min_h(px(0.0));
        }
        UiHeightMode::Unbounded => {}
    }
    page
}

fn render_ui_session_inner(
    session: UiSessionHandle,
    source_text: String,
    pinned: bool,
    height_mode: UiHeightMode,
    cbs: UiCallbacks,
) -> View {
    session.set_on_close(Rc::clone(&cbs.on_close));

    let root_ctx_keys = interaction::ViewCtx {
        session: session.clone(),
        view_id: session.top_view_id(),
        source_text: source_text.clone(),
        pinned,
        cbs: cbs.clone(),
    };
    let s_stack = session.clone();
    let s_toast = session.clone();
    let s_confirm = session.clone();

    let mut root = view()
        .relative()
        .w_full()
        .min_w(px(0.0))
        .focusable(true)
        .child(interaction::mount_ui_keybindings(root_ctx_keys))
        .child(each(
            session.stack_view_ids_sig,
            |pair| *pair,
            move |pair_sig, _idx_sig| {
                render_single_view(
                    s_stack.clone(),
                    pair_sig.get_untracked().1,
                    source_text.clone(),
                    pinned,
                    height_mode,
                    cbs.clone(),
                )
            },
        ))
        .child(interaction::render_toast_overlay(s_toast))
        .child(interaction::render_confirm_overlay(s_confirm));

    match height_mode {
        UiHeightMode::MaxHeight(mh) => {
            root = root.flex_shrink_1().min_h(px(0.0)).max_h(px(mh));
        }
        UiHeightMode::FillParent => {
            root = root.flex_1().min_h(px(0.0));
        }
        UiHeightMode::Unbounded => {}
    }
    root
}

/// Renders a live multi-view `UiSessionHandle` with keyed `each()` containers,
/// `ViewStack` preservation, 7-level IME/keyboard priority handling, native `Toast`
/// pill overlay, and native `Confirm` modal overlay.
pub fn render_ui_session(
    session: UiSessionHandle,
    source_text: String,
    pinned: bool,
    max_body_h: Option<f32>,
    cbs: UiCallbacks,
) -> View {
    let mode = max_body_h.map_or(UiHeightMode::Unbounded, UiHeightMode::MaxHeight);
    render_ui_session_inner(session, source_text, pinned, mode, cbs)
}

/// Renders a live multi-view `UiSessionHandle` filling its parent's remaining
/// height with a scrollable `blocks` viewport (`card-blocks-scroll`) and pinned
/// header/footer slots (used for detached resizable windows).
pub fn render_ui_session_fill(
    session: UiSessionHandle,
    source_text: String,
    pinned: bool,
    cbs: UiCallbacks,
) -> View {
    render_ui_session_inner(session, source_text, pinned, UiHeightMode::FillParent, cbs)
}

/// Legacy compatibility wrapper rendering a `Signal<UiDoc>` through the
/// keyed `UiSessionHandle` renderer.
pub fn render_ui_view_scrollable(
    doc_sig: Signal<UiDoc>,
    source_text: String,
    pinned: bool,
    max_body_h: Option<f32>,
    cbs: UiCallbacks,
) -> View {
    let initial = doc_sig.get_untracked();
    let session = UiSessionHandle::new(WindowId(0), initial);
    let seen_doc = stored(doc_sig.get_untracked());
    let sess_sync = session.clone();
    effect(move || {
        let next = doc_sig.get();
        let changed = seen_doc
            .try_with(|prev| {
                if *prev != next {
                    *prev = next.clone();
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
        if changed {
            sess_sync.sync_top_doc_preserving_identity(next);
        }
    });
    render_ui_session(session, source_text, pinned, max_body_h, cbs)
}

/// Legacy compatibility wrapper rendering a `Signal<UiDoc>` without outer scroll cap.
pub fn render_ui_view(
    doc_sig: Signal<UiDoc>,
    source_text: String,
    pinned: bool,
    cbs: UiCallbacks,
) -> View {
    render_ui_view_scrollable(doc_sig, source_text, pinned, None, cbs)
}
