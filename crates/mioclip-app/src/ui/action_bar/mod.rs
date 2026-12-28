//! Floating action bar buttons, preview bar, confirmation pill & overlay transitions.

use std::{cell::RefCell, rc::Rc, time::Duration};

use nsh_base::{MarkdownOptions, TextViewLinks, button, text_view, theme};
use nsh_core::canvas::LineCap;
use nsh_core::element::{AnimatedValue, ImageSrc, Painter, Radians};
use nsh_core::prelude::*;

use crate::backend::iconify::parse_iconify_id;
use crate::backend::{ActionOffer, MenuEntry};
use crate::i18n::{english, t_owned, tr};
use crate::ui::controls::{button_tooltip, button_tooltip_with_delay};
use crate::ui::icons::{IconName, icon, render_resolved_icon, resolve_icon_name, valid_inline_svg};
use crate::ui::surface::text_primary;

mod bubble;
mod layout;
mod overlay;
#[cfg(test)]
mod tests;
mod toolbar;

pub use bubble::*;
#[cfg(test)]
use bubble::{RESULT_BUBBLE_SAFETY_CHARS, result_display_text, result_full_text};
#[cfg(test)]
use layout::SCREEN_MARGIN;
pub use layout::*;
use layout::{action_caption, entry_has_visual_icon, icon_for, is_text_forced, menu_entry_caption};
use overlay::dropdown_menu_panel;
pub use overlay::*;
pub use toolbar::*;
use toolbar::{
    PREVIEW_MAX_DISPLAY_CHARS, PREVIEW_MAX_DISPLAY_LINES, RESULT_MAX_DISPLAY_CHARS,
    RESULT_MAX_DISPLAY_LINES,
};

pub(super) fn render_bar_glyph(
    inner_icon: Option<&str>,
    size: f32,
    fallback: IconName,
) -> AnyElement {
    let spec = (!is_text_forced(inner_icon))
        .then_some(inner_icon)
        .flatten();
    render_resolved_icon(spec, size, 2.0, fallback, true, move || {
        theme().popover_foreground
    })
}
