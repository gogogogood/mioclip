//! Interactive first-run Onboarding Wizard with virtual sandbox exercises,
//! macOS Accessibility guidance, mouse/touchpad adaptation, and native NSH
//! animated vector micro-illustrations (0 KB image assets).

use std::{rc::Rc, time::Duration};

use nsh_base::{ButtonElement, button, theme};
use nsh_core::{
    canvas::{LineCap, LineJoin},
    element::{AnimatedValue, CanvasArg, Painter, Radians, desktop::title_bar, input},
    prelude::*,
};

use crate::{
    backend::{AppBackend, TutorialProgress, TutorialStage},
    i18n::{t, t_owned, tf},
    ui::{
        controls::style_toolbar_button,
        icons::{IconName, icon},
        sidebar::app_icon,
        surface::{
            effective_material, is_windows_acrylic, material, style_card_surface,
            style_input_surface, text_muted, text_primary,
        },
    },
};

fn resolve_hsla(c: AdaptiveColor) -> Hsla {
    if dark() { c.dark } else { c.light }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnboardingStep {
    Welcome,
    Permission,
    Select,
    Paste,
    Tools,
}

impl OnboardingStep {
    fn to_tutorial_stage(self) -> TutorialStage {
        match self {
            Self::Welcome => TutorialStage::Welcome,
            Self::Permission => TutorialStage::Permission,
            Self::Select => TutorialStage::Select,
            Self::Paste => TutorialStage::Paste,
            Self::Tools => TutorialStage::Tools,
        }
    }
}

pub fn build_onboarding_steps(include_permission: bool) -> Vec<OnboardingStep> {
    let mut steps = vec![OnboardingStep::Welcome];
    if include_permission {
        steps.push(OnboardingStep::Permission);
    }
    steps.push(OnboardingStep::Select);
    steps.push(OnboardingStep::Paste);
    steps.push(OnboardingStep::Tools);
    steps
}

#[derive(Clone)]
pub struct OnboardingParams {
    pub backend: Rc<dyn AppBackend>,
    pub open: Signal<bool>,
    pub include_permission: bool,
    pub headless: bool,
    pub needs_ax_permission: Signal<bool>,
    pub on_open_ax_settings: Rc<dyn Fn()>,
    pub on_reset_ax_permission: Rc<dyn Fn()>,
    pub on_complete: Rc<dyn Fn()>,
    pub on_skip: Rc<dyn Fn()>,
}

fn illustration_stage(child: impl IntoElement) -> impl IntoElement {
    view()
        .w_full()
        .h(px(104.0))
        .rounded(px(10.0))
        .border_1()
        .border_color(AdaptiveColor::new(
            rgb(0x000000).opacity(0.055),
            rgb(0xFFFFFF).opacity(0.08),
        ))
        .bg(AdaptiveColor::new(
            rgb(0x000000).opacity(0.024),
            rgb(0xFFFFFF).opacity(0.04),
        ))
        .items_center()
        .justify_center()
        .overflow_hidden()
        .accessibility_elements_hidden(true)
        .child(child)
}

fn success_color() -> AdaptiveColor {
    theme().color("success").unwrap_or_else(|| theme().primary)
}

fn onboarding_primary_btn() -> ButtonElement {
    button()
        .h(px(32.0))
        .px(px(16.0))
        .rounded(px(8.0))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .bg(move || theme().primary)
        .shadow_xs()
        .hover(|s| s.opacity(0.90))
        .active(|s| if reduce_motion() { s } else { s.scale(0.97) })
        .disabled_style(|s| s.opacity(0.42))
        .focus_visible(|s| s.border_1().border_color(move || theme().ring))
        .transition_transform()
        .duration(150.0)
}

fn onboarding_secondary_btn() -> ButtonElement {
    style_toolbar_button(button())
        .h(px(32.0))
        .px(px(14.0))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .active(|s| if reduce_motion() { s } else { s.scale(0.97) })
        .transition_transform()
        .duration(150.0)
}

fn onboarding_ghost_btn() -> ButtonElement {
    button()
        .h(px(32.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .flex_row()
        .items_center()
        .justify_center()
        .hover(|s| {
            s.bg(AdaptiveColor::new(
                rgb(0x000000).opacity(0.055),
                rgb(0xFFFFFF).opacity(0.09),
            ))
        })
        .active(|s| if reduce_motion() { s } else { s.scale(0.97) })
        .focus_visible(|s| s.border_1().border_color(move || theme().primary))
        .transition_transform()
        .duration(150.0)
}

/// Loops an `AnimatedValue` from `0.0` to `1.0` smoothly while `is_alive()` is true.
fn start_loop(
    val: AnimatedValue,
    cycle_ms: f32,
    pause_ms: u64,
    is_alive: impl Fn() -> bool + 'static,
) {
    if reduce_motion() {
        val.set(0.86);
        return;
    }
    val.set(0.0);
    spawn(async move {
        loop {
            if !is_alive() {
                break;
            }
            if reduce_motion() {
                val.set(0.86);
                timer(Duration::from_millis(400)).await;
                continue;
            }
            val.set(0.0);
            let done = val.timing(1.0, cycle_ms, Easing::EaseInOut).await;
            if !done || !is_alive() {
                break;
            }
            timer(Duration::from_millis(pause_ms)).await;
        }
    });
}

/// Vector micro-animation: cursor sweeps across text -> accent highlight grows -> mini capsule rises.
fn select_demo_illustration(alive: impl Fn() -> bool + 'static) -> impl IntoElement {
    let progress = animated_value(0.0);
    let hl_scale = progress.interpolate(&[0.0, 0.14, 0.56, 1.0], &[0.02, 0.02, 1.0, 1.0]);
    let cursor_x = progress.interpolate(&[0.0, 0.14, 0.56, 1.0], &[84.0, 84.0, 236.0, 236.0]);
    let bar_alpha = progress.interpolate(&[0.0, 0.52, 0.68, 0.90, 1.0], &[0.0, 0.0, 1.0, 1.0, 0.0]);
    let bar_y = progress.interpolate(&[0.0, 0.52, 0.68, 1.0], &[28.0, 28.0, 18.0, 18.0]);
    start_loop(progress, 2600.0, 550, alive);

    illustration_stage(
        canvas(move || {
            let primary = resolve_hsla(theme().primary);
            let fg = resolve_hsla(theme().foreground);
            let muted = resolve_hsla(theme().muted_foreground);
            let card = resolve_hsla(theme().card);
            let border = resolve_hsla(theme().border);
            Painter::new()
                // Document sheet line background
                .fill_color(card)
                .stroke_color(border)
                .line_width(1.0)
                .begin_path()
                .round_rect(
                    bounds(point(px(46.0), px(44.0)), size(px(268.0), px(44.0))),
                    px(10.0),
                )
                .fill()
                .stroke()
                // Placeholder dim text bar behind selection
                .fill_color(muted.opacity(0.22))
                .begin_path()
                .round_rect(
                    bounds(point(px(84.0), px(60.0)), size(px(152.0), px(12.0))),
                    px(4.0),
                )
                .fill()
                // Growing selection highlight rectangle
                .save()
                .translate(84.0, 56.0)
                .scale(CanvasArg::from(&hl_scale), 1.0)
                .fill_color(primary.opacity(0.28))
                .begin_path()
                .round_rect(
                    bounds(point(px(0.0), px(0.0)), size(px(152.0), px(20.0))),
                    px(4.0),
                )
                .fill()
                .restore()
                // Floating mini action-bar capsule above text
                .save()
                .global_alpha(CanvasArg::from(&bar_alpha))
                .translate(114.0, CanvasArg::from(&bar_y))
                .fill_color(card)
                .stroke_color(primary.opacity(0.45))
                .line_width(1.2)
                .begin_path()
                .round_rect(
                    bounds(point(px(0.0), px(0.0)), size(px(92.0), px(24.0))),
                    px(12.0),
                )
                .fill()
                .stroke()
                .fill_color(primary)
                .begin_path()
                .arc(
                    22.0,
                    12.0,
                    3.2,
                    Radians(0.0),
                    Radians(std::f32::consts::TAU),
                )
                .fill()
                .fill_color(fg.opacity(0.55))
                .begin_path()
                .arc(
                    46.0,
                    12.0,
                    3.2,
                    Radians(0.0),
                    Radians(std::f32::consts::TAU),
                )
                .fill()
                .begin_path()
                .arc(
                    70.0,
                    12.0,
                    3.2,
                    Radians(0.0),
                    Radians(std::f32::consts::TAU),
                )
                .fill()
                .restore()
                // Moving I-beam cursor
                .save()
                .translate(CanvasArg::from(&cursor_x), 53.0)
                .stroke_color(primary)
                .line_width(2.0)
                .line_cap(LineCap::Round)
                .begin_path()
                .move_to(0.0, 0.0)
                .line_to(0.0, 26.0)
                .stroke()
                .move_to(-3.5, 0.0)
                .line_to(3.5, 0.0)
                .stroke()
                .move_to(-3.5, 26.0)
                .line_to(3.5, 26.0)
                .stroke()
                .restore()
        })
        .w(px(360.0))
        .h(px(104.0)),
    )
}

/// Vector micro-animation: long-press ripple expands -> mini Paste pill pops -> text fills box.
fn paste_demo_illustration(alive: impl Fn() -> bool + 'static) -> impl IntoElement {
    let progress = animated_value(0.0);
    let ring_scale = progress.interpolate(&[0.0, 0.42, 0.56, 1.0], &[0.35, 1.25, 1.65, 1.65]);
    let ring_alpha =
        progress.interpolate(&[0.0, 0.12, 0.42, 0.58, 1.0], &[0.0, 0.65, 0.55, 0.0, 0.0]);
    let pill_alpha =
        progress.interpolate(&[0.0, 0.40, 0.54, 0.90, 1.0], &[0.0, 0.0, 1.0, 1.0, 0.0]);
    let pill_y = progress.interpolate(&[0.0, 0.40, 0.54, 1.0], &[28.0, 28.0, 18.0, 18.0]);
    let text_scale = progress.interpolate(&[0.0, 0.66, 0.78, 1.0], &[0.0, 0.0, 1.0, 1.0]);
    start_loop(progress, 2600.0, 550, alive);

    illustration_stage(
        canvas(move || {
            let primary = resolve_hsla(theme().primary);
            let primary_fg = resolve_hsla(theme().primary_foreground);
            let card = resolve_hsla(theme().card);
            let border = resolve_hsla(theme().border);
            Painter::new()
                // Input box frame
                .fill_color(card)
                .stroke_color(primary.opacity(0.35))
                .line_width(1.2)
                .begin_path()
                .round_rect(
                    bounds(point(px(64.0), px(48.0)), size(px(232.0), px(40.0))),
                    px(10.0),
                )
                .fill()
                .stroke()
                // Hold ripple ring centered in box
                .save()
                .global_alpha(CanvasArg::from(&ring_alpha))
                .translate(180.0, 68.0)
                .scale(CanvasArg::from(&ring_scale), CanvasArg::from(&ring_scale))
                .stroke_color(primary)
                .line_width(2.0)
                .begin_path()
                .arc(0.0, 0.0, 11.0, Radians(0.0), Radians(std::f32::consts::TAU))
                .stroke()
                .restore()
                // Hold dot
                .fill_color(primary.opacity(0.75))
                .begin_path()
                .arc(
                    180.0,
                    68.0,
                    3.0,
                    Radians(0.0),
                    Radians(std::f32::consts::TAU),
                )
                .fill()
                // Floating mini Paste pill
                .save()
                .global_alpha(CanvasArg::from(&pill_alpha))
                .translate(148.0, CanvasArg::from(&pill_y))
                .fill_color(primary)
                .stroke_color(border.opacity(0.2))
                .line_width(1.0)
                .begin_path()
                .round_rect(
                    bounds(point(px(0.0), px(0.0)), size(px(64.0), px(24.0))),
                    px(12.0),
                )
                .fill()
                .fill_color(primary_fg)
                .begin_path()
                .round_rect(
                    bounds(point(px(16.0), px(9.5)), size(px(32.0), px(5.0))),
                    px(2.5),
                )
                .fill()
                .restore()
                // Pasted text bar appearing inside box
                .save()
                .translate(82.0, 62.0)
                .scale(CanvasArg::from(&text_scale), 1.0)
                .fill_color(primary.opacity(0.26))
                .begin_path()
                .round_rect(
                    bounds(point(px(0.0), px(0.0)), size(px(136.0), px(12.0))),
                    px(4.0),
                )
                .fill()
                .restore()
        })
        .w(px(360.0))
        .h(px(104.0)),
    )
}

/// Vector micro-animation: line-art mouse middle-wheel ripple -> horizontal tools bar capsule pops.
fn tools_demo_illustration(alive: impl Fn() -> bool + 'static) -> impl IntoElement {
    let progress = animated_value(0.0);
    let ripple_scale = progress.interpolate(&[0.0, 0.45, 0.65, 1.0], &[0.55, 1.65, 2.0, 2.0]);
    let ripple_alpha =
        progress.interpolate(&[0.0, 0.14, 0.48, 0.65, 1.0], &[0.0, 0.85, 0.55, 0.0, 0.0]);
    let bar_alpha = progress.interpolate(&[0.0, 0.40, 0.56, 0.90, 1.0], &[0.0, 0.0, 1.0, 1.0, 0.0]);
    let bar_y = progress.interpolate(&[0.0, 0.40, 0.56, 1.0], &[48.0, 48.0, 38.0, 38.0]);
    start_loop(progress, 2600.0, 550, alive);

    illustration_stage(
        canvas(move || {
            let primary = resolve_hsla(theme().primary);
            let fg = resolve_hsla(theme().foreground);
            let card = resolve_hsla(theme().card);
            let border = resolve_hsla(theme().border);
            Painter::new()
                // Minimal line-art mouse body
                .fill_color(card)
                .stroke_color(fg.opacity(0.45))
                .line_width(1.6)
                .line_cap(LineCap::Round)
                .line_join(LineJoin::Round)
                .begin_path()
                .round_rect(
                    bounds(point(px(94.0), px(20.0)), size(px(46.0), px(70.0))),
                    px(23.0),
                )
                .fill()
                .stroke()
                // Divider line on top of mouse
                .stroke_color(border)
                .line_width(1.2)
                .begin_path()
                .move_to(117.0, 21.0)
                .line_to(117.0, 49.0)
                .stroke()
                // Highlighted middle scroll wheel
                .fill_color(primary)
                .begin_path()
                .round_rect(
                    bounds(point(px(113.5), px(29.0)), size(px(7.0), px(14.0))),
                    px(3.5),
                )
                .fill()
                // Pulsing ripple around scroll wheel
                .save()
                .global_alpha(CanvasArg::from(&ripple_alpha))
                .translate(117.0, 36.0)
                .scale(
                    CanvasArg::from(&ripple_scale),
                    CanvasArg::from(&ripple_scale),
                )
                .stroke_color(primary)
                .line_width(1.8)
                .begin_path()
                .arc(0.0, 0.0, 10.0, Radians(0.0), Radians(std::f32::consts::TAU))
                .stroke()
                .restore()
                // Floating horizontal demo Tools Bar capsule
                .save()
                .global_alpha(CanvasArg::from(&bar_alpha))
                .translate(166.0, CanvasArg::from(&bar_y))
                .fill_color(card)
                .stroke_color(primary.opacity(0.45))
                .line_width(1.2)
                .begin_path()
                .round_rect(
                    bounds(point(px(0.0), px(0.0)), size(px(116.0), px(30.0))),
                    px(15.0),
                )
                .fill()
                .stroke()
                .fill_color(primary)
                .begin_path()
                .round_rect(
                    bounds(point(px(12.0), px(9.0)), size(px(24.0), px(12.0))),
                    px(6.0),
                )
                .fill()
                .fill_color(fg.opacity(0.28))
                .begin_path()
                .round_rect(
                    bounds(point(px(46.0), px(9.0)), size(px(24.0), px(12.0))),
                    px(6.0),
                )
                .fill()
                .begin_path()
                .round_rect(
                    bounds(point(px(80.0), px(9.0)), size(px(24.0), px(12.0))),
                    px(6.0),
                )
                .fill()
                .restore()
        })
        .w(px(360.0))
        .h(px(104.0)),
    )
}

fn status_badge(
    done: bool,
    waiting_text: SharedString,
    done_text: SharedString,
) -> impl IntoElement {
    view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(9.0))
        .border_1()
        .style_with(move |s| {
            if done {
                s.bg(move || success_color().opacity(0.11))
                    .border_color(move || success_color().opacity(0.35))
            } else {
                s.bg(AdaptiveColor::new(
                    rgb(0x000000).opacity(0.025),
                    rgb(0xFFFFFF).opacity(0.04),
                ))
                .border_color(AdaptiveColor::new(
                    rgb(0x000000).opacity(0.07),
                    rgb(0xFFFFFF).opacity(0.09),
                ))
            }
        })
        .child(if done {
            icon(IconName::Check, 14.0, 2.2, success_color).into_element()
        } else {
            icon(IconName::Info, 14.0, 2.0, move || theme().muted_foreground).into_element()
        })
        .child(
            text(if done { done_text } else { waiting_text })
                .flex_1()
                .text_size(px(12.5))
                .text_color(move || if done { text_primary() } else { text_muted() }),
        )
}

fn feature_pill(glyph: IconName, title: SharedString, desc: SharedString) -> impl IntoElement {
    style_card_surface(view())
        .flex_1()
        .gap(px(8.0))
        .p(px(14.0))
        .items_start()
        .child(
            view()
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(8.0))
                .bg(move || theme().primary.opacity(0.12))
                .items_center()
                .justify_center()
                .child(icon(glyph, 15.0, 2.0, move || theme().primary)),
        )
        .child(
            view()
                .gap(px(2.0))
                .child(
                    text(title)
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_primary),
                )
                .child(
                    text(desc)
                        .text_size(px(11.5))
                        .text_color(text_muted)
                        .number_of_lines(1),
                ),
        )
}

pub fn onboarding_view(params: OnboardingParams) -> impl IntoElement {
    let steps = Rc::new(build_onboarding_steps(params.include_permission));
    let total_steps = steps.len();
    let step_idx = signal(0_usize);
    let progress = signal(TutorialProgress::default());
    let has_mouse = signal(true);
    let paste_input_val = signal(String::new());
    let last_rev = stored(0_u64);
    let select_sample = stored(t("Hello MioClip! Select this text to try"));

    // Detect external middle-button mouse off the UI thread once when onboarding initializes.
    {
        spawn(async move {
            if let Ok(detected) =
                blocking(mioclip_core::tools_trigger::has_middle_button_mouse).await
            {
                let _ = has_mouse.try_set(detected);
            }
        });
    }

    // Keep backend tutorial sandbox stage synced with the active step while open.
    {
        let b_stage = params.backend.clone();
        let steps_eff = Rc::clone(&steps);
        let open_sig = params.open;
        effect(move || {
            let is_open = open_sig.get();
            let idx = step_idx.get().min(steps_eff.len() - 1);
            if !is_open {
                b_stage.set_tutorial_stage(TutorialStage::Off);
                return;
            }
            let st = steps_eff[idx].to_tutorial_stage();
            b_stage.set_tutorial_stage(st);
        });
    }

    // Lightweight progress poll strictly while open on an interactive exercise step.
    {
        let b_poll = params.backend.clone();
        let steps_poll = Rc::clone(&steps);
        let open_sig = params.open;
        spawn(async move {
            loop {
                timer(Duration::from_millis(120)).await;
                if !untracked(|| open_sig.try_get()).unwrap_or(false) {
                    continue;
                }
                let cur_step = untracked(|| step_idx.try_get())
                    .map(|i| steps_poll[i.min(steps_poll.len() - 1)])
                    .unwrap_or(OnboardingStep::Welcome);
                if !matches!(
                    cur_step,
                    OnboardingStep::Select | OnboardingStep::Paste | OnboardingStep::Tools
                ) {
                    continue;
                }
                let snap = b_poll.tutorial_progress();
                let prev_rev = last_rev.try_with(|r| *r).unwrap_or(0);
                if snap.revision != prev_rev {
                    let _ = last_rev.try_with(|r| *r = snap.revision);
                    if snap.paste_applied && !snap.pasted_text.is_empty() {
                        let _ = paste_input_val.try_set(snap.pasted_text.clone());
                    }
                    let _ = progress.try_set(snap);
                }
            }
        });
    }

    let steps_can_next = Rc::clone(&steps);
    let needs_ax = params.needs_ax_permission;
    let can_advance = move || -> bool {
        let idx = step_idx.get().min(steps_can_next.len() - 1);
        let p = progress.get();
        match steps_can_next[idx] {
            OnboardingStep::Welcome => true,
            OnboardingStep::Permission => !needs_ax.get(),
            OnboardingStep::Select => p.select_shown || p.select_copied,
            OnboardingStep::Paste => p.paste_shown || p.paste_applied,
            OnboardingStep::Tools => p.tools_shown || p.tools_used,
        }
    };

    let steps_body = Rc::clone(&steps);
    let open_body = params.open;
    let b_tools = params.backend.clone();
    let on_ax = Rc::clone(&params.on_open_ax_settings);
    let on_reset_ax = Rc::clone(&params.on_reset_ax_permission);
    let headless = params.headless;

    let header = view()
        .flex_shrink_0()
        .w_full()
        .flex_row()
        .items_center()
        .justify_center()
        .window_drag(true)
        .style_with(move |s| {
            if headless {
                s.h(px(28.0)).px(px(16.0))
            } else {
                let tb = title_bar();
                let h = tb.top.0.max(38.0);
                s.h(px(h)).px(px(78.0))
            }
        })
        .child(
            text(move || {
                let _ = crate::i18n::language();
                let idx = step_idx.get().min(total_steps.saturating_sub(1));
                if idx == 0 {
                    SharedString::from("MioClip")
                } else {
                    SharedString::from(tf(
                        "Step %{current} of %{total}",
                        &[("current", &idx), ("total", &total_steps.saturating_sub(1))],
                    ))
                }
            })
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .tabular_nums()
            .text_color(text_muted),
        );

    let body = dynamic(move || {
        let _ = crate::i18n::language();
        let idx = step_idx.get().min(steps_body.len() - 1);
        let step = steps_body[idx];
        let b_t = b_tools.clone();
        let on_ax_b = Rc::clone(&on_ax);
        let on_reset_ax_b = Rc::clone(&on_reset_ax);
        let is_alive = move || {
            untracked(|| open_body.try_get()).unwrap_or(false)
                && untracked(|| step_idx.try_get()).unwrap_or(0) == idx
        };

        untracked(move || {
            match step {
            OnboardingStep::Welcome => view()
                .flex_1()
                .justify_center()
                .items_center()
                .gap(px(18.0))
                .child(
                    view()
                        .rounded(px(16.0))
                        .shadow_md()
                        .child(image(app_icon()).w(px(68.0)).h(px(68.0)).rounded(px(16.0))),
                )
                .child(
                    view()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            text(|| t_owned("Welcome to MioClip"))
                                .text_size(px(24.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .letter_spacing(px(-0.35))
                                .text_color(text_primary),
                        )
                        .child(
                            text(|| {
                                t_owned("A lightweight selection & quick tools bar. Try 3 core gestures in 30 seconds.")
                            })
                            .text_size(px(13.0))
                            .text_color(text_muted),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .gap(px(10.0))
                        .pt(px(6.0))
                        .child(feature_pill(
                            IconName::Type,
                            t_owned("Selection bar"),
                            t_owned("Pop up on selection"),
                        ))
                        .child(feature_pill(
                            IconName::Paste,
                            t_owned("Quick Paste"),
                            t_owned("Hold or double-click"),
                        ))
                        .child(feature_pill(
                            IconName::Wrench,
                            t_owned("Tools bar"),
                            t_owned("Quick tools anywhere"),
                        )),
                )
                .into_element(),

            OnboardingStep::Permission => view()
                .flex_1()
                .justify_center()
                .gap(px(14.0))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .child(
                            view()
                                .w(px(40.0))
                                .h(px(40.0))
                                .rounded(px(11.0))
                                .bg(move || theme().primary.opacity(0.12))
                                .items_center()
                                .justify_center()
                                .child(icon(IconName::Shield, 20.0, 1.9, move || theme().primary)),
                        )
                        .child(
                            view()
                                .flex_1()
                                .gap(px(3.0))
                                .child(
                                    text(|| t_owned("Grant Accessibility Permission"))
                                        .text_size(px(18.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .letter_spacing(px(-0.25))
                                        .text_color(text_primary),
                                )
                                .child(
                                    text(|| {
                                        t_owned("macOS requires this permission to detect selection and hold gestures.")
                                    })
                                    .text_size(px(12.5))
                                    .text_color(text_muted),
                                ),
                        ),
                )
                .child(
                    style_card_surface(view())
                        .p(px(14.0))
                        .gap(px(12.0))
                        .child(dynamic(move || {
                            let missing = needs_ax.get();
                            status_badge(
                                !missing,
                                t_owned("Permission not granted yet. Click below to enable it in System Settings."),
                                t_owned("Accessibility permission granted. You're ready to continue."),
                            )
                            .into_element()
                        }))
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_start()
                                .gap(px(8.0))
                                .child(
                                    onboarding_primary_btn()
                                        .test_id("onboarding-ax-btn")
                                        .h(px(34.0))
                                        .on_press(move || on_ax_b())
                                        .child(
                                            text(|| t_owned("Open System Settings"))
                                                .text_size(px(13.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(move || theme().primary_foreground),
                                        )
                                        .child(icon(IconName::ExternalLink, 13.0, 2.0, move || {
                                            theme().primary_foreground
                                        })),
                                )
                                .child(when(
                                    move || needs_ax.get(),
                                    move || {
                                        let on_reset = Rc::clone(&on_reset_ax_b);
                                        onboarding_secondary_btn()
                                            .test_id("onboarding-ax-reset-btn")
                                            .accessibility_label(move || {
                                                Some(t_owned("Reset Permission"))
                                            })
                                            .h(px(34.0))
                                            .on_press(move || on_reset())
                                            .child(icon(
                                                IconName::RotateCcw,
                                                13.0,
                                                2.0,
                                                text_primary,
                                            ))
                                            .child(
                                                text(|| t_owned("Reset Permission"))
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(text_primary),
                                            )
                                    },
                                )),
                        )
                        .child(when(
                            move || needs_ax.get(),
                            move || {
                                text(|| {
                                    t_owned("Reset stale macOS permission records after updating or reinstalling.")
                                })
                                .text_size(px(11.5))
                                .text_color(text_muted)
                            },
                        )),
                )
                .into_element(),

            OnboardingStep::Select => view()
                .flex_1()
                .justify_center()
                .gap(px(14.0))
                .child(
                    view()
                        .gap(px(3.0))
                        .child(
                            text(|| t_owned("Step 1: Select text to pop up"))
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .letter_spacing(px(-0.25))
                                .text_color(text_primary),
                        )
                        .child(
                            text(|| t_owned("Drag to select any text below to summon the live action bar."))
                                .text_size(px(12.5))
                                .text_color(text_muted),
                        ),
                )
                .child(
                    style_card_surface(view())
                        .p(px(14.0))
                        .gap(px(12.0))
                        .child(select_demo_illustration(is_alive))
                        .child(
                            style_input_surface(input())
                                .test_id("onboarding-select-input")
                                .readonly(true)
                                .h(px(40.0))
                                .px(px(13.0))
                                .rounded(px(9.0))
                                .cursor(Cursor::Text)
                                .text_size(px(14.0))
                                .text_color(text_primary)
                                .focus(|s| s.border_color(move || theme().primary))
                                .label(move || t_owned("Selection practice text box"))
                                .value(move || select_sample.with(|s| s.clone())),
                        )
                        .child(
                            view().h(px(1.0)).w_full().bg(AdaptiveColor::new(
                                rgb(0x000000).opacity(0.06),
                                rgb(0xFFFFFF).opacity(0.08),
                            )),
                        )
                        .child(dynamic(move || {
                            let p = progress.get();
                            let done = p.select_shown || p.select_copied;
                            status_badge(
                                done,
                                t_owned("Waiting: drag to select the text above"),
                                if p.select_copied {
                                    t_owned("Action bar shown & copied! Ready for the next step.")
                                } else {
                                    t_owned("Action bar popped up! Try Copy or Uppercase, or continue.")
                                },
                            )
                            .into_element()
                        })),
                )
                .into_element(),

            OnboardingStep::Paste => view()
                .flex_1()
                .justify_center()
                .gap(px(14.0))
                .child(
                    view()
                        .gap(px(3.0))
                        .child(
                            text(|| t_owned("Step 2: Hold or double-click to paste"))
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .letter_spacing(px(-0.25))
                                .text_color(text_primary),
                        )
                        .child(
                            text(|| {
                                t_owned("Press and hold for ~0.5s, or double-click inside the input below to pop up Paste.")
                            })
                            .text_size(px(12.5))
                            .text_color(text_muted),
                        ),
                )
                .child(
                    style_card_surface(view())
                        .p(px(14.0))
                        .gap(px(12.0))
                        .child(paste_demo_illustration(is_alive))
                        .child(
                            style_input_surface(input())
                                .test_id("onboarding-paste-input")
                                .h(px(40.0))
                                .px(px(13.0))
                                .rounded(px(9.0))
                                .cursor(Cursor::Text)
                                .text_size(px(14.0))
                                .text_color(text_primary)
                                .placeholder_color(move || resolve_hsla(text_muted()))
                                .placeholder(move || {
                                    t_owned("Hold or double-click here to pop up Paste").to_string()
                                })
                                .focus(|s| s.border_color(move || theme().primary))
                                .label(move || t_owned("Paste practice input"))
                                .value(move || paste_input_val.get())
                                .on_change(move |v: &str| paste_input_val.set(v.to_owned())),
                        )
                        .child(
                            view().h(px(1.0)).w_full().bg(AdaptiveColor::new(
                                rgb(0x000000).opacity(0.06),
                                rgb(0xFFFFFF).opacity(0.08),
                            )),
                        )
                        .child(dynamic(move || {
                            let p = progress.get();
                            let done = p.paste_shown || p.paste_applied;
                            status_badge(
                                done,
                                t_owned("Waiting: press & hold or double-click inside the box above"),
                                if p.paste_applied {
                                    t_owned("Pasted successfully! On to the final step.")
                                } else {
                                    t_owned("Paste bar popped up! Try clicking Paste, or continue.")
                                },
                            )
                            .into_element()
                        })),
                )
                .into_element(),

            OnboardingStep::Tools => view()
                .flex_1()
                .justify_center()
                .gap(px(14.0))
                .child(
                    view()
                        .gap(px(3.0))
                        .child(
                            text(|| t_owned("Step 3: Quick Tools Bar"))
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .letter_spacing(px(-0.25))
                                .text_color(text_primary),
                        )
                        .child(dynamic(move || {
                            let mouse = has_mouse.get();
                            text(if mouse {
                                t_owned("Hold the middle mouse button for ~0.3s to summon the demo tools bar (paused in games & fullscreen).")
                            } else {
                                t_owned("No external 3-button mouse detected. Click below to preview the demo tools bar.")
                            })
                            .text_size(px(12.5))
                            .text_color(text_muted)
                            .into_element()
                        })),
                )
                .child(
                    style_card_surface(view())
                        .p(px(14.0))
                        .gap(px(12.0))
                        .child(tools_demo_illustration(is_alive))
                        .child(dynamic(move || {
                            let mouse = has_mouse.get();
                            let p = progress.get();
                            let done = p.tools_shown || p.tools_used;
                            let highlight_primary = !mouse && !done;
                            let b_btn = b_t.clone();
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .px(px(12.0))
                                .py(px(9.0))
                                .rounded(px(9.0))
                                .border_1()
                                .border_color(AdaptiveColor::new(
                                    rgb(0x000000).opacity(0.06),
                                    rgb(0xFFFFFF).opacity(0.08),
                                ))
                                .bg(AdaptiveColor::new(
                                    rgb(0x000000).opacity(0.02),
                                    rgb(0xFFFFFF).opacity(0.035),
                                ))
                                .child(
                                    text(if mouse {
                                        t_owned("Using a trackpad or no middle button?")
                                    } else {
                                        t_owned("Bind a shortcut anytime in Settings -> Shortcuts & triggers")
                                    })
                                    .flex_1()
                                    .text_size(px(12.0))
                                    .text_color(text_muted),
                                )
                                .child(
                                    button()
                                        .test_id("onboarding-preview-tools")
                                        .h(px(30.0))
                                        .px(px(12.0))
                                        .rounded(px(8.0))
                                        .flex_row()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(5.0))
                                        .border_1()
                                        .border_color(move || theme().primary.opacity(0.45))
                                        .bg(move || {
                                            if highlight_primary {
                                                theme().primary
                                            } else {
                                                theme().primary.opacity(0.10)
                                            }
                                        })
                                        .hover(|s| s.opacity(0.90))
                                        .active(|s| {
                                            if reduce_motion() {
                                                s
                                            } else {
                                                s.scale(0.97)
                                            }
                                        })
                                        .focus_visible(|s| {
                                            s.border_1().border_color(move || theme().ring)
                                        })
                                        .transition_transform()
                                        .duration(150.0)
                                        .on_press(move || {
                                            let _ = b_btn.trigger_tutorial_tools_bar();
                                        })
                                        .child(
                                            text(if mouse {
                                                t_owned("Preview now")
                                            } else {
                                                t_owned("Preview demo tools bar")
                                            })
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(move || {
                                                if highlight_primary {
                                                    theme().primary_foreground
                                                } else {
                                                    theme().primary
                                                }
                                            }),
                                        ),
                                )
                                .into_element()
                        }))
                        .child(
                            view().h(px(1.0)).w_full().bg(AdaptiveColor::new(
                                rgb(0x000000).opacity(0.06),
                                rgb(0xFFFFFF).opacity(0.08),
                            )),
                        )
                        .child(dynamic(move || {
                            let p = progress.get();
                            let done = p.tools_shown || p.tools_used;
                            status_badge(
                                done,
                                t_owned("Waiting: hold middle-click or click the preview button above"),
                                if p.tools_used {
                                    t_owned("All set! Click Finish to open MioClip.")
                                } else {
                                    t_owned("Tools bar opened! Try a demo command, or finish anytime.")
                                },
                            )
                            .into_element()
                        })),
                )
                .into_element(),
        }
        })
    });

    let on_skip = Rc::clone(&params.on_skip);
    let on_skip_esc = Rc::clone(&params.on_skip);
    let on_complete = Rc::clone(&params.on_complete);
    let is_last = move || step_idx.get() + 1 >= total_steps;

    let footer = view()
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .pt(px(14.0))
        .border_t_1()
        .border_color(AdaptiveColor::new(
            rgb(0x000000).opacity(0.07),
            rgb(0xFFFFFF).opacity(0.08),
        ))
        .child(
            onboarding_ghost_btn()
                .test_id("onboarding-skip")
                .on_press(move || on_skip())
                .child(
                    text(|| t_owned("Skip"))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(text_muted),
                ),
        )
        .child({
            let mut dots = view().flex_row().items_center().gap(px(6.0));
            for i in 0..total_steps {
                dots = dots.child(view().h(px(6.0)).rounded_full().style_with(move |s| {
                    let cur = step_idx.get();
                    if cur == i {
                        s.w(px(18.0)).bg(move || theme().primary)
                    } else if i < cur {
                        s.w(px(6.0)).bg(move || theme().primary.opacity(0.45))
                    } else {
                        s.w(px(6.0)).bg(AdaptiveColor::new(
                            rgb(0x000000).opacity(0.14),
                            rgb(0xFFFFFF).opacity(0.20),
                        ))
                    }
                }));
            }
            dots
        })
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(when(
                    move || step_idx.get() > 0,
                    move || {
                        onboarding_secondary_btn()
                            .test_id("onboarding-prev")
                            .on_press(move || {
                                let cur = step_idx.get_untracked();
                                if cur > 0 {
                                    step_idx.set(cur - 1);
                                }
                            })
                            .child(
                                text(|| t_owned("Back"))
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(text_primary),
                            )
                    },
                ))
                .child({
                    let can_adv_dis = can_advance.clone();
                    onboarding_primary_btn()
                        .test_id("onboarding-next")
                        .disabled(move || !can_adv_dis())
                        .on_press(move || {
                            if !can_advance() {
                                return;
                            }
                            let cur = step_idx.get_untracked();
                            if cur + 1 >= total_steps {
                                on_complete();
                            } else {
                                step_idx.set(cur + 1);
                            }
                        })
                        .child(
                            text(move || {
                                if step_idx.get() == 0 {
                                    t_owned("Get Started")
                                } else if is_last() {
                                    t_owned("Finish")
                                } else {
                                    t_owned("Inspect")
                                }
                            })
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(move || theme().primary_foreground),
                        )
                }),
        );

    view()
        .test_id("onboarding-root")
        .w_full()
        .h_full()
        .flex_1()
        .on_key_down(move |ev: &nsh_core::keyboard::KeyEvent| {
            if ev.key.as_ref().eq_ignore_ascii_case("escape")
                || ev.code.as_ref().eq_ignore_ascii_case("Escape")
            {
                on_skip_esc();
            }
        })
        .bg(move || {
            let eff = effective_material(material());
            if eff == crate::ui::surface::WindowMaterial::None {
                theme().background
            } else if is_windows_acrylic(eff) {
                AdaptiveColor::new(rgb(0xF4F5F7).opacity(0.48), rgb(0x1A1A1E).opacity(0.48))
            } else {
                AdaptiveColor::new(rgb(0xFFFFFF).opacity(0.0), rgb(0x000000).opacity(0.0))
            }
        })
        .child(header)
        .child(
            view()
                .flex_1()
                .w_full()
                .px(px(26.0))
                .pt(px(4.0))
                .pb(px(22.0))
                .gap(px(14.0))
                .child(body)
                .child(footer),
        )
}
