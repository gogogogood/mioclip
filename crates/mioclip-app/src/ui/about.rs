//! About page.

use std::rc::Rc;

use nsh_base::{button, theme};
use nsh_core::prelude::*;

use crate::{
    i18n::english,
    ui::{
        controls::button_tooltip,
        icons::{IconName, icon, svg_icon},
        surface::{style_card_surface, text_muted, text_primary},
        update_card::update_card,
    },
    updater::UpdaterController,
};

pub const GITHUB_REPO_URL: &str = "https://github.com/mioclip/mioclip";
pub const QQ_GROUP_URL: &str = "https://qm.qq.com/q/7HQbCOH2mY";

// Remix Icon `ri:qq-fill` (Apache-2.0) single-path monochrome penguin mark.
const QQ_ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M19.914 14.529a32 32 0 0 0-.676-1.886l-.91-2.246c.002-.026.013-.468.013-.696C18.34 5.86 16.508 2 12 2S5.66 5.86 5.66 9.7c0 .229.011.671.012.697l-.91 2.246a32 32 0 0 0-.675 1.886c-.86 2.737-.581 3.87-.369 3.895c.455.054 1.771-2.06 1.771-2.06c0 1.224.637 2.822 2.016 3.976c-.515.157-1.147.399-1.554.695c-.365.267-.319.54-.253.65c.289.481 4.955.307 6.303.157c1.347.15 6.014.324 6.302-.158c.066-.11.112-.382-.253-.649c-.407-.296-1.039-.538-1.555-.695c1.379-1.154 2.016-2.752 2.016-3.977c0 0 1.316 2.115 1.771 2.06c.212-.025.49-1.157-.37-3.894"/></svg>"##;

pub fn about_page(
    updater: UpdaterController,
    priority: impl Fn() -> String + 'static,
    on_priority: Rc<dyn Fn(&str)>,
) -> impl IntoElement {
    let ver = updater.version_text();

    let hero = style_card_surface(view())
        .p_6()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            view()
                .flex_1()
                .gap_1()
                .child(
                    text("MioClip")
                        .text_size(px(22.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_primary),
                )
                .child({
                    #[cfg(target_os = "macos")]
                    let os_label = "macOS";
                    #[cfg(target_os = "linux")]
                    let os_label = "Linux";
                    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                    let os_label = "Windows";
                    text(format!("v{ver} · {os_label}"))
                        .text_size(px(13.0))
                        .text_color(text_muted)
                }),
        )
        .child(round_link_btn(
            icon(IconName::Github, 20.0, 2.0, move || theme().foreground),
            move || {
                SharedString::from(if english() {
                    "GitHub repository"
                } else {
                    "GitHub 仓库"
                })
            },
            GITHUB_REPO_URL,
        ))
        .child(round_link_btn(
            icon(IconName::Globe, 20.0, 2.0, move || theme().foreground),
            move || {
                SharedString::from(if english() {
                    "MioClip website"
                } else {
                    "MioClip 官网"
                })
            },
            "https://mioclip.github.io/",
        ))
        .child(round_link_btn(
            svg_icon(QQ_ICON_SVG, 20.0, move || theme().foreground),
            move || {
                SharedString::from(if english() {
                    "Join QQ Group"
                } else {
                    "加入 QQ 交流群"
                })
            },
            QQ_GROUP_URL,
        ));

    view()
        .gap(px(12.0))
        .child(hero)
        .child(update_card(updater, priority, on_priority))
}

fn round_link_btn(
    icon_el: impl IntoElement,
    label: impl Fn() -> SharedString + 'static,
    url: &'static str,
) -> impl IntoElement {
    let label_rc: Rc<dyn Fn() -> SharedString> = Rc::new(label);
    let label_a11y = label_rc.clone();
    let on_press_open = move || {
        let target_url = if matches!(url, "https://mioclip.github.io/") {
            if english() {
                "https://mioclip.github.io/"
            } else {
                "https://mioclip.github.io/zh/"
            }
        } else {
            url
        };
        drop(open_url(target_url));
    };
    button()
        .w_9()
        .h_9()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(move || theme().muted)
        .hover(|s| {
            s.bg(move || {
                theme()
                    .color("sidebar-accent")
                    .unwrap_or_else(|| theme().muted)
            })
        })
        .active(|s| s.opacity(0.70))
        .focus_visible(|s| s.border_1().border_color(move || theme().primary))
        .accessibility_label(move || Some(label_a11y()))
        .tooltip(button_tooltip(move || label_rc()))
        .on_press(on_press_open)
        .child(icon_el)
}
