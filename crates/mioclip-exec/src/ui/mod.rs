//! Declarative UI engine protocol, pure-Rust state model, and runtime envelopes.
//!
//! Extensions emit pure JSON node trees via `mioclip.showUI(...)` and incremental
//! atomic updates via `mioclip.patchUI(...)`, `mioclip.setUIState(...)`,
//! `mioclip.toast(...)`, `mioclip.pushUI(...)`, and `mioclip.popUI()`.
//! The host executes updates inside a pure-Rust transaction engine without keeping
//! a JS VM alive, and re-enters the extension statelessly on callback events.

pub mod model;
pub mod normalize;
pub mod ops;
pub mod runtime;
pub mod sanitize;
pub mod schema;

#[cfg(test)]
mod tests;

pub use model::{ApplyResult, NodeKey, ParentSlot, UiModel, UiModelEffect, UiTxError, ViewMeta};
pub use normalize::{normalize_batch_json, normalize_single_patch_json, parse_ui_doc_json};
pub use ops::{BatchMode, NodePropsPatch, PatchField, UiNodePatch, UiOp, UiUpdate};
pub use runtime::{
    EnvelopeOutcome, ExecutionId, ExecutionRegistry, UiEnvelope, UiSession, ViewId, ViewInstance,
    WindowId,
};
pub use sanitize::{
    MAX_BATCH_OPS, MAX_DEPTH, MAX_NODES, MAX_STATE_BYTES, MAX_TEXT_CHARS, MAX_TIMER_INTERVAL_MS,
    MAX_TIMERS_PER_VIEW, MAX_UPDATE_JSON_BYTES, MAX_VIEW_STACK, MAX_VIEW_TEXT_BYTES,
    MIN_TIMER_INTERVAL_MS, interpolate_template, interpolate_ui_values, sanitize_input_value,
    sanitize_input_value_with_multiline,
};
pub use schema::{
    BubbleWindowOpts, ConfirmSpec, NodeCommon, NodeStyle, NodeVisibility, ScrollToSpec, StyleRef,
    ToastSpec, UiActionRef, UiActionSpec, UiColor, UiDoc, UiEventPayload, UiMenuItem, UiNode,
    UiPadding, UiRect, UiSelectOption, UiTabItem, UiTimerSpec,
};
