//! Floating action bar buttons, preview bar, confirmation pill & overlay transitions.

use std::{cell::RefCell, rc::Rc, time::Duration};

use nsh_base::{MarkdownOptions, TextViewLinks, button, text_view, theme};
use nsh_core::canvas::LineCap;
use nsh_core::element::{AnimatedValue, ImageSrc, Painter, Radians};
use nsh_core::prelude::*;

use crate::backend::app_icon::{
    app_icon_cache_revision, get_cached_app_icon, parse_app_icon_path, prefetch_app_icon,
};
use crate::backend::iconify::{
    get_cached_svg, icon_cache_revision, parse_iconify_id, resolve_cached_svg,
};
use crate::backend::{ActionOffer, MenuEntry};
use crate::i18n::{english, t_owned};
use crate::ui::controls::{button_tooltip, button_tooltip_with_delay};
use crate::ui::icons::{IconName, icon, resolve_icon_name, svg_icon, valid_inline_svg};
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
    let inline_svg = resolve_cached_svg(inner_icon);
    if let Some(svg_str) = inline_svg {
        return svg_icon(svg_str, size, move || theme().popover_foreground).into_element();
    }
    if let Some((prefix, name)) = parse_iconify_id(inner_icon) {
        let fallback_ic = resolve_icon_name(inner_icon).unwrap_or(fallback);
        return dynamic(move || {
            let _ = icon_cache_revision();
            if let Some(svg_str) = get_cached_svg(&prefix, &name) {
                svg_icon(svg_str, size, move || theme().popover_foreground).into_element()
            } else {
                icon(fallback_ic, size, 2.0, move || theme().popover_foreground).into_element()
            }
        })
        .into_element();
    }
    if let Some(app_path) = parse_app_icon_path(inner_icon) {
        if let Some(uri) = get_cached_app_icon(&app_path) {
            return image(ImageSrc::from(SharedString::from(uri)))
                .w(px(size))
                .h(px(size))
                .object_fit(ResizeMode::Contain)
                .rounded(px(3.0))
                .flex_shrink_0()
                .into_element();
        }
        prefetch_app_icon(&app_path);
        return dynamic(move || {
            let _ = app_icon_cache_revision();
            if let Some(uri) = get_cached_app_icon(&app_path) {
                image(ImageSrc::from(SharedString::from(uri)))
                    .w(px(size))
                    .h(px(size))
                    .object_fit(ResizeMode::Contain)
                    .rounded(px(3.0))
                    .flex_shrink_0()
                    .into_element()
            } else {
                icon(IconName::AppWindow, size, 2.0, move || {
                    theme().popover_foreground
                })
                .into_element()
            }
        })
        .into_element();
    }
    let name = if is_text_forced(inner_icon) {
        fallback
    } else {
        resolve_icon_name(inner_icon).unwrap_or(fallback)
    };
    icon(name, size, 2.0, move || theme().popover_foreground).into_element()
}
