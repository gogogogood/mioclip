use super::*;

#[test]
fn custom_text_caption_handles_multibyte_utf8_without_panic() {
    assert_eq!(custom_text_caption(Some("中文长标题测试")), None);
    assert_eq!(custom_text_caption(Some("🚀✨🔥🎉")), None);
    assert_eq!(
        custom_text_caption(Some("  TEXT:译AI🚀  ")),
        Some("译AI🚀".to_owned())
    );
    assert_eq!(custom_text_caption(Some("text:   ")), None);
}

#[test]
fn result_display_text_truncates_long_and_multiline_cjk_safely() {
    let short = "zhōng wén";
    assert_eq!(result_display_text(short), short);

    let long_cjk = "汉".repeat(RESULT_MAX_DISPLAY_CHARS + 60);
    let cut = result_display_text(&long_cjk);
    assert!(cut.ends_with('…'));
    assert_eq!(cut.chars().count(), RESULT_MAX_DISPLAY_CHARS + 1);

    let many_lines = (1..=(RESULT_MAX_DISPLAY_LINES + 4))
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let cut_lines = result_display_text(&many_lines);
    assert!(cut_lines.ends_with('…'));
    assert_eq!(cut_lines.lines().count(), RESULT_MAX_DISPLAY_LINES);
}

#[test]
fn result_bubble_size_fits_long_wrapped_cjk_and_caps_cleanly() {
    let para = "MioClip 将 PopClip 工作流原生地带入 Windows:在任何应用程序中选择文本，光标旁边会出现一个轻量级操作栏——可随时搜索、翻译、复制、打开链接、格式化代码，或触发您自己的 QuickJS/shell 脚本。采用纯 Rust 和 NSH(nsh 0.1.1) Direct2D 原生 UI 运行时构建，MioClip 可完全消除 Electron/WebView 膨胀，实现 0 个空闲的唤醒/秒、0% 的空闲 CPU，以及后台托盘中的超低内存占用。";
    let state = ResultBubbleState {
        rev: 1,
        x: 400.0,
        y: 300.0,
        place: BarPlace::Below,
        text: para.into(),
        ok: true,
        pastable: false,
        large: false,
        preview: false,
        image_svg: None,
        image_data_uri: None,
        image_file_path: None,
        image_size: None,
        bubble_id: 0,
        window: Default::default(),
        ui_doc: None,
        work_area: Some([0.0, 0.0, 1920.0, 1080.0]),
    };
    let (w, h) = result_bubble_size(&state);
    assert_eq!(w, 400.0);
    assert!(
        h >= 210.0,
        "expected >= 210.0 for long wrapped CJK, got {h}"
    );

    let huge_std = ResultBubbleState {
        text: "汉".repeat(1500),
        ..state.clone()
    };
    assert!(result_bubble_size(&huge_std).1 <= 320.0);

    let huge_preview = ResultBubbleState {
        text: "汉".repeat(1500),
        preview: true,
        ..state.clone()
    };
    assert!(result_bubble_size(&huge_preview).1 <= 440.0);

    let tiny_area = ResultBubbleState {
        text: "汉".repeat(1500),
        work_area: Some([0.0, 0.0, 800.0, 220.0]),
        ..state.clone()
    };
    assert!(result_bubble_size(&tiny_area).1 <= 168.0);

    let img_state = ResultBubbleState {
        text: "https://mioclip.github.io/".into(),
        image_svg: Some(
            "<svg viewBox=\"0 0 10 10\"><rect width=\"10\" height=\"10\"/></svg>".into(),
        ),
        image_size: Some((240.0, 240.0)),
        ..state.clone()
    };
    let (iw, ih) = result_bubble_size(&img_state);
    assert_eq!(iw, 276.0);
    assert!((300.0..=720.0).contains(&ih));

    let large_img = ResultBubbleState {
        image_size: Some((640.0, 480.0)),
        ..img_state.clone()
    };
    let (lw, lh) = result_bubble_size(&large_img);
    assert_eq!(lw, 676.0);
    assert_eq!(lh, 558.0);

    let img_tiny = ResultBubbleState {
        work_area: Some([0.0, 0.0, 400.0, 240.0]),
        ..large_img
    };
    let (tw, th) = result_bubble_size(&img_tiny);
    assert!(tw <= 344.0);
    assert!(th <= 190.0);
}

#[test]
fn should_render_markdown_detects_rich_syntax_and_skips_plain_text() {
    assert!(should_render_markdown("# Heading\nbody"));
    assert!(should_render_markdown("Here is **bold** text"));
    assert!(should_render_markdown("- item 1\n- item 2"));
    assert!(should_render_markdown("1. first\n2. second"));
    assert!(should_render_markdown("```js\nconsole.log(1)\n```"));
    assert!(should_render_markdown("Use `mioclip` now"));
    assert!(should_render_markdown(
        "[MioClip](https://mioclip.github.io)"
    ));
    assert!(should_render_markdown("a\n---\nb"));
    assert!(should_render_markdown("> quoted line"));

    assert!(!should_render_markdown("408"));
    assert!(!should_render_markdown("hello world"));
    assert!(!should_render_markdown("Line 0\nLine 1\nLine 2"));
    assert!(!should_render_markdown("price: $12.34"));
}

#[test]
fn result_full_text_preserves_long_text_up_to_safety_cap() {
    let long_ok = "汉".repeat(4_000);
    assert_eq!(result_full_text(&long_ok), long_ok);

    let too_long = "a".repeat(RESULT_BUBBLE_SAFETY_CHARS + 50);
    let capped = result_full_text(&too_long);
    assert!(capped.ends_with('…'));
    assert_eq!(capped.chars().count(), RESULT_BUBBLE_SAFETY_CHARS + 1);
}

#[test]
fn overlay_layout_keeps_pill_stationary_and_flips_on_work_area() {
    let mk_offer = |title: &str, submenu: Vec<MenuEntry>| ActionOffer {
        title: title.into(),
        icon: Some("folder".into()),
        separator: false,
        deferred_wait: false,
        has_submenu: !submenu.is_empty(),
        primary_action: false,
        submenu,
    };
    let state = ActionBarState {
        x: 400.0,
        y: 300.0,
        rev: 1,
        place: BarPlace::Below,
        labels: vec![
            mk_offer("Copy", vec![]),
            mk_offer(
                "Tools",
                vec![
                    MenuEntry {
                        id: 2,
                        title: "Format".into(),
                        icon: Some("code".into()),
                        separator: false,
                        deferred_wait: false,
                        primary_action: false,
                        children: vec![MenuEntry {
                            id: 3,
                            title: "Bold".into(),
                            icon: None,
                            separator: false,
                            deferred_wait: false,
                            primary_action: false,
                            children: vec![],
                        }],
                    },
                    MenuEntry {
                        id: 4,
                        title: "Clean".into(),
                        icon: None,
                        separator: true,
                        deferred_wait: false,
                        primary_action: false,
                        children: vec![],
                    },
                ],
            ),
        ],
        is_tools_bar: false,
        work_area: Some([0.0, 0.0, 1280.0, 720.0]),
    };

    let closed = compute_overlay_layout(&state, &[]);
    let open1 = compute_overlay_layout(&state, &[1]);
    let open2 = compute_overlay_layout(&state, &[1, 0]);

    // Screen position of the main pill must stay identical when dropdowns open/cascade.
    assert_eq!(closed.win_x + closed.pill_x, open1.win_x + open1.pill_x);
    assert_eq!(closed.win_y + closed.pill_y, open1.win_y + open1.pill_y);
    assert_eq!(closed.win_x + closed.pill_x, open2.win_x + open2.pill_x);
    assert_eq!(closed.win_y + closed.pill_y, open2.win_y + open2.pill_y);
    assert_eq!(open1.panels.len(), 1);
    assert_eq!(open1.panels[0].h, BAR_HEIGHT);
    assert!(!open1.panels[0].opens_upward);
    assert!(open1.panels[0].y >= state.y as f32 + BAR_HEIGHT);
    assert_eq!(open2.panels.len(), 2);
    assert_eq!(open2.panels[1].h, BAR_HEIGHT);
    assert!(open2.panels[1].y >= open2.panels[0].y + BAR_HEIGHT);

    // Left-alignment: level 0 aligns to triggering button left edge (-3px border+pad);
    // level 1 aligns to its parent folder button left edge (-3px border+pad).
    let (btn_off_x, _) = button_x_range(&state.labels, 1);
    let pill_left = open1.win_x + open1.pill_x;
    assert_eq!(open1.panels[0].x, (pill_left + btn_off_x - 3.0).round());
    let (sub_off_x, _) = menu_entry_x_range(&open2.panels[0].items, 0);
    assert_eq!(
        open2.panels[1].x,
        (open2.panels[0].x + sub_off_x - 3.0).round()
    );

    // Near the right edge, dropdown shifts left to stay within work_area.
    let mut near_right = state.clone();
    near_right.x = 1230.0;
    let clamped_right = compute_overlay_layout(&near_right, &[1]);
    assert!(clamped_right.panels[0].x + clamped_right.panels[0].w <= 1280.0 - SCREEN_MARGIN);

    // When 1 level fits below but 2 levels do not, opening level 1 of a 2-level submenu
    // must already flip upward and reserve full cascade headroom so expanding/collapsing
    // level 2 keeps panel 0 and the overlay window bounds completely stationary.
    let mut mid_bottom = state.clone();
    mid_bottom.y = 610.0;
    let one_flipped = compute_overlay_layout(&mid_bottom, &[1]);
    let two_flipped = compute_overlay_layout(&mid_bottom, &[1, 0]);
    assert_eq!(one_flipped.panels.len(), 1);
    assert!(one_flipped.panels[0].opens_upward);
    assert_eq!(two_flipped.panels.len(), 2);
    assert!(two_flipped.panels[0].opens_upward);
    assert!(two_flipped.panels[1].opens_upward);
    assert_eq!(one_flipped.panels[0].y, two_flipped.panels[0].y);
    assert_eq!(one_flipped.win_y, two_flipped.win_y);
    assert_eq!(one_flipped.win_h, two_flipped.win_h);
    assert_eq!(one_flipped.pill_y, two_flipped.pill_y);
    assert!(two_flipped.panels[0].y + BAR_HEIGHT <= mid_bottom.y as f32);
    assert!(two_flipped.panels[1].y + BAR_HEIGHT <= two_flipped.panels[0].y);
    assert!(
        overlay_visual_aabb(&two_flipped)[1] < overlay_visual_aabb(&one_flipped)[1],
        "visual AABB should exclude reserved transparent headroom"
    );

    // A flat 1-level sibling submenu at the same position still opens downward.
    let mut flat_sibling = mid_bottom.clone();
    flat_sibling.labels.push(mk_offer(
        "Flat",
        vec![MenuEntry {
            id: 5,
            title: "Item".into(),
            icon: None,
            separator: false,
            deferred_wait: false,
            primary_action: false,
            children: vec![],
        }],
    ));
    let flat_open = compute_overlay_layout(&flat_sibling, &[2]);
    assert_eq!(flat_open.panels.len(), 1);
    assert!(!flat_open.panels[0].opens_upward);

    // Near the bottom edge, the dropdown flips upward above the pill.
    let mut near_bottom = state.clone();
    near_bottom.y = 670.0;
    let flipped = compute_overlay_layout(&near_bottom, &[1]);
    assert!(flipped.panels[0].opens_upward);
    assert!(flipped.panels[0].y + flipped.panels[0].h <= near_bottom.y as f32);
    assert_eq!(flipped.win_y + flipped.pill_y, near_bottom.y.round() as f32);
    assert_eq!(find_menu_action(&state, 3).unwrap().0, "Bold");

    // Single-character text buttons keep a minimum 32px width across all presets.
    assert_eq!(
        action_width(&ActionOffer {
            title: "B".into(),
            icon: Some("text:B".into()),
            separator: false,
            deferred_wait: false,
            has_submenu: false,
            primary_action: false,
            submenu: vec![],
        }),
        32.0
    );
    assert_eq!(
        menu_entry_width(&MenuEntry {
            id: 9,
            title: ">".into(),
            icon: Some("text:>".into()),
            separator: false,
            deferred_wait: false,
            primary_action: false,
            children: vec![],
        }),
        32.0
    );

    // Visual AABB excludes shadow padding and expands to include open submenus.
    let closed_aabb = overlay_visual_aabb(&closed);
    let open_aabb = overlay_visual_aabb(&open1);
    assert!(open_aabb[3] > closed_aabb[3]);
    assert_eq!(
        aabb_distance_dip(closed_aabb[0] + 10.0, closed_aabb[1] + 10.0, closed_aabb),
        0.0
    );
    assert_eq!(
        aabb_distance_dip(closed_aabb[0] - 25.0, closed_aabb[1] + 10.0, closed_aabb),
        25.0
    );
    assert_eq!(
        aabb_distance_dip(closed_aabb[2] + 3.0, closed_aabb[3] + 4.0, closed_aabb),
        5.0
    );

    // BarMetrics presets keep icon-to-icon spacing fixed at 12.0 and min_text_btn_w at 32.0.
    assert_eq!(BAR_HEIGHT, 40.0);
    for (raw, expected_h) in [(0u8, 36.0), (1u8, 40.0), (2u8, 44.0), (3u8, 48.0)] {
        let m = BarMetrics::for_size(raw);
        assert_eq!(m.bar_h, expected_h);
        assert_eq!(m.min_text_btn_w, 32.0);
        assert_eq!(m.icon_btn_w - m.icon_size, 12.0);
        let lo = compute_overlay_layout_for(&state, &[1], raw);
        assert_eq!(lo.panels[0].h, expected_h);
    }

    // UiScale multiplies all bar dimensions cleanly.
    for (factor, expected_h) in [
        (1.1, 44.0),
        (1.2, 48.0),
        (1.3, 52.0),
        (1.4, 56.0),
        (1.5, 60.0),
    ] {
        assert!((BarMetrics::for_size_scaled(1, factor).bar_h - expected_h).abs() < 0.01);
        let lo = compute_overlay_layout_scaled(&state, &[1], 1, factor);
        assert!((lo.panels[0].h - expected_h).abs() < 0.01);
    }
}

fn mk_offer(title: &str, icon: &str, separator: bool) -> ActionOffer {
    ActionOffer {
        title: title.into(),
        icon: Some(icon.into()),
        separator,
        deferred_wait: false,
        has_submenu: false,
        primary_action: false,
        submenu: Vec::new(),
    }
}

#[test]
fn overflow_collapse_count_width_and_action_lookup() {
    let m = BarMetrics::for_size(1);
    let six: Vec<ActionOffer> = (0..6)
        .map(|i| mk_offer(&format!("A{i}"), "copy", false))
        .collect();
    // Unlimited and within width: untouched.
    assert_eq!(
        collapse_overflow_actions_with_label(&six, 0, Some(1000.0), m, "更多").len(),
        6
    );
    // Exactly at max_items: untouched.
    assert_eq!(
        collapse_overflow_actions_with_label(&six, 6, Some(1000.0), m, "更多").len(),
        6
    );

    // 7 items with max_items=6: 5 real buttons + `...` containing IDs 5 and 6.
    let mut seven = six.clone();
    seven.push(mk_offer("A6", "paste", false));
    seven[5].separator = true;
    seven[5].submenu.push(MenuEntry {
        id: 99,
        title: "Child".into(),
        icon: Some("code".into()),
        separator: false,
        deferred_wait: false,
        primary_action: false,
        children: Vec::new(),
    });
    let collapsed = collapse_overflow_actions_with_label(&seven, 6, Some(1000.0), m, "更多");
    assert_eq!(collapsed.len(), 6);
    let more = &collapsed[5];
    assert!(more.has_submenu && !more.primary_action);
    assert_eq!(more.submenu.len(), 2);
    assert_eq!(more.submenu[0].id, 5);
    assert!(!more.submenu[0].separator);
    assert_eq!(more.submenu[0].children.len(), 1);
    assert_eq!(more.submenu[1].id, 6);

    // find_menu_action must resolve ID 5 to real item "A5", not synthetic "更多".
    let st = ActionBarState {
        x: 0.0,
        y: 0.0,
        rev: 1,
        place: BarPlace::Below,
        labels: collapsed,
        is_tools_bar: false,
        work_area: Some([0.0, 0.0, 1280.0, 720.0]),
    };
    assert_eq!(find_menu_action(&st, 5).unwrap().0, "A5");
    assert_eq!(find_menu_action(&st, 6).unwrap().0, "A6");

    // Screen-width fallback when max_items = 0.
    let sixteen: Vec<ActionOffer> = (0..16)
        .map(|i| mk_offer(&format!("A{i}"), "copy", false))
        .collect();
    let narrow = collapse_overflow_actions_with_label(&sixteen, 0, Some(220.0), m, "更多");
    assert!(bar_width_for(&narrow, m) <= 220.0);
    let last = narrow.last().unwrap();
    assert!(last.has_submenu);
    // Overflow dropdown itself chunks cleanly when wider than narrow max_width.
    assert!(menu_bar_width_for(&last.submenu, m) <= 220.0);
    assert!(last.submenu.last().unwrap().id == u32::MAX);
}

#[test]
fn main_pill_clamps_horizontally_within_work_area() {
    let mk_offer = |title: &str, icon: &str| ActionOffer {
        title: title.into(),
        icon: Some(icon.into()),
        separator: false,
        deferred_wait: false,
        has_submenu: false,
        primary_action: false,
        submenu: Vec::new(),
    };
    let labels = vec![
        mk_offer("Copy", "copy"),
        mk_offer("Search", "search"),
        mk_offer("Cut", "scissors"),
        mk_offer("Paste", "clipboard"),
        mk_offer("Translate", "languages"),
        mk_offer("More", "dots"),
    ];
    let left_edge = ActionBarState {
        x: 10.0,
        y: 200.0,
        rev: 1,
        place: BarPlace::Below,
        labels: labels.clone(),
        is_tools_bar: false,
        work_area: Some([0.0, 25.0, 1280.0, 720.0]),
    };
    let lo_left = compute_overlay_layout(&left_edge, &[]);
    assert!(
        lo_left.win_x + lo_left.pill_x >= SCREEN_MARGIN,
        "pill clipped left: {}",
        lo_left.win_x + lo_left.pill_x
    );

    let right_edge = ActionBarState {
        x: 1270.0,
        ..left_edge
    };
    let lo_right = compute_overlay_layout(&right_edge, &[]);
    assert!(
        lo_right.win_x + lo_right.pill_x + lo_right.pill_w <= 1280.0 - SCREEN_MARGIN,
        "pill clipped right: {} + {}",
        lo_right.win_x + lo_right.pill_x,
        lo_right.pill_w
    );
}

#[test]
fn labeled_icon_helpers_and_widths_cover_all_modes() {
    assert_eq!(split_labeled_icon(Some("folder")), (Some("folder"), false));
    assert_eq!(
        split_labeled_icon(Some("labeled:folder")),
        (Some("folder"), true)
    );
    assert_eq!(
        split_labeled_icon(Some("  LABELED: appicon:C:\\Windows\\explorer.exe ")),
        (Some(r"appicon:C:\Windows\explorer.exe"), true)
    );
    assert_eq!(
        split_labeled_icon(Some("labeled:iconify:mdi:home")),
        (Some("iconify:mdi:home"), true)
    );
    assert_eq!(split_labeled_icon(Some("labeled:   ")), (None, true));
    assert_eq!(format_labeled_icon("folder", true), "labeled:folder");
    assert_eq!(
        format_labeled_icon("labeled:folder", true),
        "labeled:folder"
    );
    assert_eq!(format_labeled_icon("labeled:folder", false), "folder");

    let m = BarMetrics::for_size(1);
    let icon_only = action_width_for(
        &ActionOffer {
            title: "Docs".into(),
            icon: Some("folder".into()),
            separator: false,
            deferred_wait: false,
            has_submenu: false,
            primary_action: false,
            submenu: Vec::new(),
        },
        m,
    );
    assert_eq!(icon_only, m.icon_btn_w);

    let labeled_prefix = action_width_for(
        &ActionOffer {
            title: "Docs".into(),
            icon: Some("labeled:folder".into()),
            separator: false,
            deferred_wait: false,
            has_submenu: false,
            primary_action: false,
            submenu: Vec::new(),
        },
        m,
    );
    assert!(labeled_prefix > m.icon_btn_w);

    let app_icon_only = menu_entry_width_for(
        &MenuEntry {
            id: 1,
            title: "Explorer".into(),
            icon: Some(r"appicon:C:\Windows\explorer.exe".into()),
            separator: false,
            deferred_wait: false,
            primary_action: false,
            children: Vec::new(),
        },
        m,
    );
    assert_eq!(app_icon_only, m.icon_btn_w);

    let app_icon_with_title = menu_entry_width_for(
        &MenuEntry {
            id: 2,
            title: "Explorer".into(),
            icon: Some(r"labeled:appicon:C:\Windows\explorer.exe".into()),
            separator: false,
            deferred_wait: false,
            primary_action: false,
            children: Vec::new(),
        },
        m,
    );
    assert!(app_icon_with_title > m.icon_btn_w);
    assert!(app_icon_with_title <= 168.0 * m.scale);

    let text_only = action_width_for(
        &ActionOffer {
            title: "Docs".into(),
            icon: Some("text".into()),
            separator: false,
            deferred_wait: false,
            has_submenu: false,
            primary_action: false,
            submenu: Vec::new(),
        },
        m,
    );
    assert!(text_only < labeled_prefix);
}

#[test]
fn vertical_submenu_layout_stacks_down_cascades_right_and_flips_on_edges() {
    let sub_leaf = |id, title: &str, sep| MenuEntry {
        id,
        title: title.into(),
        icon: Some("code".into()),
        separator: sep,
        deferred_wait: false,
        primary_action: false,
        children: Vec::new(),
    };
    let nested_folder = MenuEntry {
        id: 20,
        title: "More Formats".into(),
        icon: Some("folder".into()),
        separator: true,
        deferred_wait: false,
        primary_action: false,
        children: vec![
            sub_leaf(21, "Upper Case", false),
            sub_leaf(22, "Lower Case", false),
        ],
    };
    let state = ActionBarState {
        x: 400.0,
        y: 200.0,
        rev: 1,
        place: BarPlace::Below,
        work_area: Some([0.0, 0.0, 1280.0, 720.0]),
        is_tools_bar: false,
        labels: vec![
            ActionOffer {
                title: "Copy".into(),
                icon: Some("copy".into()),
                separator: false,
                deferred_wait: false,
                has_submenu: false,
                primary_action: false,
                submenu: Vec::new(),
            },
            ActionOffer {
                title: "Tools".into(),
                icon: Some("folder".into()),
                separator: false,
                deferred_wait: false,
                has_submenu: true,
                primary_action: false,
                submenu: vec![sub_leaf(10, "Translate", false), nested_folder],
            },
        ],
    };

    let lo = compute_overlay_layout_with_submenu(&state, &[1, 1], 1, 1.0, true);
    assert_eq!(lo.panels.len(), 2);
    let p0 = &lo.panels[0];
    let p1 = &lo.panels[1];
    assert!(p0.vertical);
    assert!(!p0.opens_upward);
    assert!(!p0.opens_left);
    assert!((156.0..=248.0).contains(&p0.w), "p0.w={}", p0.w);
    // 2 rows * 30px + 1 separator * 7px + 10px frame
    assert_eq!(p0.h, 77.0);
    assert!(p1.vertical);
    assert!(!p1.opens_left);
    assert!(
        p1.x >= p0.x + p0.w,
        "p1.x={} p0.right={}",
        p1.x,
        p0.x + p0.w
    );
    assert!(p1.y >= p0.y);

    // Near right edge: nested Level 1 flips to the left of Level 0.
    let near_right = ActionBarState {
        x: 1200.0,
        ..state.clone()
    };
    let lo_r = compute_overlay_layout_with_submenu(&near_right, &[1, 1], 1, 1.0, true);
    assert!(lo_r.panels[1].opens_left);
    assert!(
        lo_r.panels[1].x + lo_r.panels[1].w <= lo_r.panels[0].x,
        "expected left flip: p1.right={} p0.x={}",
        lo_r.panels[1].x + lo_r.panels[1].w,
        lo_r.panels[0].x
    );

    // Near bottom edge: Level 0 flips upward above main pill.
    let near_bottom = ActionBarState { y: 670.0, ..state };
    let lo_b = compute_overlay_layout_with_submenu(&near_bottom, &[1], 1, 1.0, true);
    assert!(lo_b.panels[0].opens_upward);
    assert!(lo_b.panels[0].y + lo_b.panels[0].h <= near_bottom.y as f32);
}

#[test]
fn vertical_submenu_never_exceeds_work_area_or_overlaps_pill_in_tight_screens() {
    let sub_leaf = |id, title: &str| MenuEntry {
        id,
        title: title.into(),
        icon: Some("code".into()),
        separator: false,
        deferred_wait: false,
        primary_action: false,
        children: Vec::new(),
    };
    let assert_within_work_area = |panels: &[DropdownPanelRect], [wl, wt, wr, wb]: [f32; 4]| {
        for p in panels {
            assert!(
                p.x >= wl + SCREEN_MARGIN - 0.01,
                "panel {} left={} < min={}",
                p.level,
                p.x,
                wl + SCREEN_MARGIN
            );
            assert!(
                p.x + p.w <= wr - SCREEN_MARGIN + 0.01,
                "panel {} right={} > max={}",
                p.level,
                p.x + p.w,
                wr - SCREEN_MARGIN
            );
            assert!(
                p.y >= wt + SCREEN_MARGIN - 0.01,
                "panel {} top={} < min={}",
                p.level,
                p.y,
                wt + SCREEN_MARGIN
            );
            assert!(
                p.y + p.h <= wb - SCREEN_MARGIN + 0.01,
                "panel {} bottom={} > max={}",
                p.level,
                p.y + p.h,
                wb - SCREEN_MARGIN
            );
        }
    };

    // 1. Mid-screen tight vertical space: 18-item submenu shrinks to fit without overlapping pill.
    let many_items: Vec<MenuEntry> = (0..18)
        .map(|i| sub_leaf(100 + i, &format!("Very Long Action Entry #{i}")))
        .collect();
    let wa_short = [0.0, 0.0, 1024.0, 520.0];
    let state_short = ActionBarState {
        x: 500.0,
        y: 250.0,
        rev: 1,
        place: BarPlace::Below,
        work_area: Some(wa_short),
        is_tools_bar: false,
        labels: vec![ActionOffer {
            title: "Tools".into(),
            icon: Some("folder".into()),
            separator: false,
            deferred_wait: false,
            has_submenu: true,
            primary_action: false,
            submenu: many_items,
        }],
    };
    let lo_short = compute_overlay_layout_with_submenu(&state_short, &[0], 1, 1.0, true);
    let p0 = &lo_short.panels[0];
    let pill_top = lo_short.win_y + lo_short.pill_y;
    let pill_bottom = pill_top + BarMetrics::for_size_scaled(1, 1.0).bar_h;
    assert_within_work_area(&lo_short.panels, wa_short);
    assert!(
        p0.h < vertical_menu_height_for(&p0.items, BarMetrics::for_size_scaled(1, 1.0)),
        "expected vertical menu to shrink and scroll, h={}",
        p0.h
    );
    if p0.opens_upward {
        assert!(
            p0.y + p0.h <= pill_top,
            "upward panel overlaps pill: p0.bottom={} pill_top={}",
            p0.y + p0.h,
            pill_top
        );
    } else {
        assert!(
            p0.y >= pill_bottom,
            "downward panel overlaps pill: p0.top={} pill_bottom={}",
            p0.y,
            pill_bottom
        );
    }

    // 2. 3-level cascade near right edge: Level 1 flips left, Level 2 keeps cascading left.
    let deep_tree = ActionOffer {
        title: "Root".into(),
        icon: Some("folder".into()),
        separator: false,
        deferred_wait: false,
        has_submenu: true,
        primary_action: false,
        submenu: vec![MenuEntry {
            id: 1,
            title: "Level 1 Folder".into(),
            icon: Some("folder".into()),
            separator: false,
            deferred_wait: false,
            primary_action: false,
            children: vec![MenuEntry {
                id: 2,
                title: "Level 2 Folder".into(),
                icon: Some("folder".into()),
                separator: false,
                deferred_wait: false,
                primary_action: false,
                children: vec![sub_leaf(3, "Leaf Action")],
            }],
        }],
    };
    let wa_right = [0.0, 0.0, 1280.0, 720.0];
    let state_right = ActionBarState {
        x: 1220.0,
        y: 120.0,
        rev: 1,
        place: BarPlace::Below,
        work_area: Some(wa_right),
        is_tools_bar: false,
        labels: vec![deep_tree.clone()],
    };
    let lo_deep = compute_overlay_layout_with_submenu(&state_right, &[0, 0, 0], 1, 1.0, true);
    assert_eq!(lo_deep.panels.len(), 3);
    assert!(lo_deep.panels[1].opens_left);
    assert!(lo_deep.panels[2].opens_left);
    assert!(
        lo_deep.panels[2].x + lo_deep.panels[2].w <= lo_deep.panels[1].x,
        "level 2 should stay left of level 1: l2.right={} l1.x={}",
        lo_deep.panels[2].x + lo_deep.panels[2].w,
        lo_deep.panels[1].x
    );
    assert_within_work_area(&lo_deep.panels, wa_right);

    // 3. Ultra-narrow/short secondary monitor with negative coordinates: no clamp panic.
    let wa_neg = [-1920.0, -400.0, -1620.0, -120.0];
    let state_neg = ActionBarState {
        x: -1650.0,
        y: -240.0,
        rev: 1,
        place: BarPlace::Below,
        work_area: Some(wa_neg),
        is_tools_bar: false,
        labels: vec![deep_tree],
    };
    let lo_neg = compute_overlay_layout_with_submenu(&state_neg, &[0, 0, 0], 1, 1.0, true);
    assert_eq!(lo_neg.panels.len(), 3);
    assert_within_work_area(&lo_neg.panels, wa_neg);
}
