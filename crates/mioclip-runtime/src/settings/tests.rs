use super::*;

#[test]
fn a_missing_file_is_a_first_run_not_an_error() {
    let (settings, warnings) = Settings::load(Path::new("does/not/exist.json"));
    assert_eq!(settings, Settings::default());
    assert!(warnings.is_empty());
}

#[test]
fn known_keys_are_read() {
    let (settings, warnings) = Settings::from_value(&json!({
        "version": 1,
        "auto trigger": false,
        "clipboard fallback": false,
        "start with windows": true,
        "hotkey": "Ctrl+Shift+Space",
    }));
    assert!(!settings.auto_trigger);
    assert!(!settings.clipboard_fallback);
    assert!(settings.start_with_windows);
    assert_eq!(settings.hotkey, "Ctrl+Shift+Space");
    assert!(warnings.is_empty());
}

#[test]
fn absent_keys_keep_their_defaults() {
    let (settings, warnings) = Settings::from_value(&json!({ "version": 1 }));
    assert_eq!(settings, Settings::default());
    assert!(settings.app_rules.is_empty());
    assert!(warnings.is_empty());
}

/// The point of `extra`: a downgrade followed by an upgrade must not lose
/// whatever the newer build was storing.
#[test]
fn unknown_keys_survive_a_round_trip() {
    let original = json!({
        "version": 1,
        "auto trigger": false,
        "future feature": { "nested": [1, 2] },
    });
    let (settings, _) = Settings::from_value(&original);
    let written = settings.to_value();
    assert_eq!(written["future feature"], original["future feature"]);
    assert_eq!(written["auto trigger"], json!(false));
}

/// A stale value from a future version must not win over this build's.
#[test]
fn extra_cannot_shadow_a_key_we_own() {
    let mut settings = Settings {
        auto_trigger: true,
        ..Settings::default()
    };
    settings
        .extra
        .insert("auto trigger".into(), json!("nonsense"));
    assert_eq!(settings.to_value()["auto trigger"], json!(true));
}

#[test]
fn a_wrong_type_warns_and_falls_back() {
    let (settings, warnings) = Settings::from_value(&json!({ "auto trigger": "yes" }));
    assert!(settings.auto_trigger, "kept the default");
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("auto trigger"));
}

#[test]
fn the_bar_offset_is_read_and_may_be_negative() {
    let (settings, warnings) = Settings::from_value(&json!({ "bar offset": -6 }));
    assert_eq!(settings.bar_offset, -6);
    assert!(warnings.is_empty());
}

/// A stray digit should not park the bar off the edge of the screen.
#[test]
fn an_absurd_bar_offset_is_refused() {
    let (settings, warnings) = Settings::from_value(&json!({ "bar offset": 99999 }));
    assert_eq!(settings.bar_offset, 0);
    assert_eq!(warnings.len(), 1);
}

#[test]
fn a_fractional_bar_offset_is_refused() {
    let (settings, warnings) = Settings::from_value(&json!({ "bar offset": 4.5 }));
    assert_eq!(settings.bar_offset, 0);
    assert_eq!(warnings.len(), 1);
}

#[test]
fn an_empty_hotkey_is_accepted_for_disabling_the_hotkey() {
    let (settings, warnings) = Settings::from_value(&json!({ "hotkey": "  " }));
    assert_eq!(settings.hotkey, "");
    assert_eq!(warnings.len(), 0);
}

#[test]
fn invalid_theme_and_language_are_refused_with_warnings() {
    let (settings, warnings) = Settings::from_value(&json!({
        "theme": 257,
        "language": -5
    }));
    assert_eq!(settings.theme, 0);
    assert_eq!(settings.language, 0);
    assert_eq!(warnings.len(), 2);

    let (settings_str, warnings_str) = Settings::from_value(&json!({
        "theme": "rainbow",
        "language": "klingon"
    }));
    assert_eq!(settings_str.theme, 0);
    assert_eq!(settings_str.language, 0);
    assert_eq!(warnings_str.len(), 2);

    let (settings_valid, warnings_valid) = Settings::from_value(&json!({
        "theme": 1,
        "language": 1
    }));
    assert_eq!(settings_valid.theme, 1);
    assert_eq!(settings_valid.language, 1);
    assert!(warnings_valid.is_empty());
}

#[test]
fn a_newer_version_warns_but_still_loads() {
    let (settings, warnings) = Settings::from_value(&json!({
        "version": CURRENT_VERSION + 1,
        "auto trigger": false,
    }));
    assert!(!settings.auto_trigger);
    assert_eq!(warnings.len(), 1);
}

#[test]
fn a_non_object_file_falls_back_to_defaults() {
    let (settings, warnings) = Settings::from_value(&json!([1, 2, 3]));
    assert_eq!(settings, Settings::default());
    assert_eq!(warnings.len(), 1);
}

#[test]
fn sync_cannot_read_or_override_local_fields() {
    let (settings, _) = Settings::from_value(&json!({
        "hotkey":"Ctrl+Alt+T",
        "shortcut enabled":true,
        "start with windows":true,
        "silent start":true,
        "update priority":"official",
        "future field":true,
        "clipboard fallback":false,
        "extension options":{"demo":{"note":"hello"}},
        "secret extension options":{"demo":{"token":"private"}},
        "local extension options":{"demo":{"binPath":"C:\\tool.exe"}},
        "extension sources":{"demo":"https://example.com/demo.zip"},
        "app rules":[],
        "excluded urls":["figma.com"],
        "theme":1,
        "accent":"purple",
        "window material":"acrylic",
        "language":2
    }));
    let shared = settings.sync_value();
    for key in [
        "theme",
        "accent",
        "window material",
        "ui scale",
        "bar size",
        "bar max items",
        "bar offset",
        "bar offset x",
        "hotkey",
        "shortcut enabled",
        "start with windows",
        "silent start",
        "update priority",
        "local extension options",
        "secret extension options",
        "future field",
    ] {
        assert!(shared.get(key).is_none(), "unexpected shared key: {key}");
    }
    for key in [
        "clipboard fallback",
        "extension options",
        "extension sources",
        "app rules",
        "excluded urls",
        "language",
    ] {
        assert!(shared.get(key).is_some(), "missing shared key: {key}");
    }
    let mut local = settings.local_value();
    assert!(local.get("language").is_none());
    assert!(local.get("extension options").is_none());
    assert!(local.get("secret extension options").is_none());
    assert_eq!(local["theme"], 1);
    assert_eq!(local["accent"], "purple");
    assert_eq!(local["window material"], "acrylic");
    assert_eq!(
        local["local extension options"]["demo"]["binPath"],
        "C:\\tool.exe"
    );
    assert_eq!(local["future field"], true);
    local["language"] = json!(1);
    let merged = Settings::combine(
        json!({
            "language":2,
            "theme":0,
            "hotkey":"bad",
            "extension options":{"demo":{"note":"synced"}},
            "local extension options":{"demo":{"binPath":"bad"}},
            "injected":1
        }),
        local,
    );
    assert_eq!(merged["language"], 2);
    assert_eq!(merged["theme"], 1);
    assert_eq!(merged["hotkey"], "Ctrl+Alt+T");
    assert_eq!(merged["extension options"]["demo"]["note"], "synced");
    assert_eq!(
        merged["local extension options"]["demo"]["binPath"],
        "C:\\tool.exe"
    );
    assert!(merged.get("injected").is_none());
}

#[test]
fn save_then_load_is_the_identity() {
    let dir = std::env::temp_dir().join("mioclip-settings-test");
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("settings.json");

    let mut original = Settings {
        auto_trigger: false,
        clipboard_fallback: false,
        hold_trigger: false,
        hold_trigger_ms: 750,
        start_with_windows: true,
        hotkey: "Ctrl+Alt+X".into(),
        bar_offset: -4,
        bar_offset_x: 16,
        extension_order: vec!["mioclip.paste".into(), "a.popclipext".into()],
        disabled_extensions: vec!["b.popclipext".into()],
        extension_folders: Vec::new(),
        extension_options: [(
            "com.mioclip.search".into(),
            [("engine".into(), "google".into())].into(),
        )]
        .into(),
        secret_extension_options: [(
            "com.mioclip.ai".into(),
            [("api_key".into(), "sk-top-secret".into())].into(),
        )]
        .into(),
        local_extension_options: [(
            "com.mioclip.tool".into(),
            [("exe".into(), r"C:\Tools\tool.exe".into())].into(),
        )]
        .into(),
        extension_sources: std::collections::HashMap::new(),
        extension_icons: [("com.example.translate".into(), "translate".into())].into(),
        app_rules: vec![
            mioclip_core::AppRule::disabled("photoshop.exe"),
            mioclip_core::AppRule::pure_uia("excel.exe"),
        ],
        other_platform_app_rules: [(
            (if cfg!(target_os = "macos") {
                "windows"
            } else {
                "macos"
            })
            .into(),
            vec![mioclip_core::AppRule::disabled("com.apple.Preview")],
        )]
        .into(),
        extension_app_filters: std::collections::HashMap::new(),
        store_sources: Vec::new(),
        other_platform_extension_app_filters: std::collections::HashMap::new(),
        excluded_urls: vec!["figma.com".into(), "*.notion.site".into()],
        theme: 1,
        language: 1,
        language_code: None,
        click_feedback: ClickFeedback::Off,
        tooltip_speed: TooltipSpeed::Fast,
        submenu_layout: SubmenuLayout::Vertical,
        bar_size: BarSize::Large,
        tools_bar_size: BarSize::Compact,
        bar_max_items: 10,
        ui_scale: UiScale::Scale120,
        cloud_provider: CloudProvider::S3,
        verbose_diagnostic_log: true,
        command_hotkeys: std::collections::HashMap::new(),
        command_icons: std::collections::HashMap::new(),
        extension_position_modes: std::collections::HashMap::new(),
        tools_order: Vec::new(),
        tools_folders: Vec::new(),
        disabled_commands: Vec::new(),
        enabled_commands: Vec::new(),
        tools_hotkey: "Ctrl+Shift+Space".into(),
        tools_extra_trigger: ToolsExtraTrigger::MiddleButtonHold,
        tools_middle_hold_sensitivity: ToolsMiddleHoldSensitivity::Normal,
        onboarding_version: 0,
        tools_rules: Vec::new(),
        other_platform_tools_rules: std::collections::HashMap::new(),
        clipboard_hotkey: String::new(),
        extra: Map::new(),
    };
    original.extra.insert("scratch".into(), json!(7));

    original.save(&path).expect("save");
    assert!(dir.join("local").join("locals.json").is_file());
    assert!(dir.join("local").join("secrets.json").is_file());
    assert!(!dir.join("locals.json").exists());
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("sk-top-secret")
    );
    assert!(
        !std::fs::read_to_string(dir.join("local").join("locals.json"))
            .unwrap()
            .contains("sk-top-secret")
    );
    let (loaded, warnings) = Settings::load(&path);
    assert_eq!(loaded, original);
    assert!(warnings.is_empty());

    let secrets_file = dir.join("local").join("secrets.json");
    let raw_secrets = std::fs::read_to_string(&secrets_file).unwrap();
    #[cfg(target_os = "windows")]
    {
        assert!(!raw_secrets.contains("sk-top-secret"));
        assert!(raw_secrets.contains("dpapi:"));
    }
    // Re-saving unchanged settings preserves the existing encrypted file verbatim.
    original.save(&path).expect("re-save");
    assert_eq!(std::fs::read_to_string(&secrets_file).unwrap(), raw_secrets);

    // Legacy plaintext secrets.json still loads and gets protected on save.
    std::fs::write(
        &secrets_file,
        serde_json::json!({ "com.example.ai": { "api_key": "sk-legacy-plain" } }).to_string(),
    )
    .unwrap();
    let (legacy_loaded, legacy_warnings) = Settings::load(&path);
    assert!(legacy_warnings.is_empty());
    assert_eq!(
        legacy_loaded.secret_extension_options["com.example.ai"]["api_key"],
        "sk-legacy-plain"
    );
    legacy_loaded.save(&path).expect("upgrade-save");
    #[cfg(target_os = "windows")]
    assert!(
        std::fs::read_to_string(&secrets_file)
            .unwrap()
            .contains("dpapi:")
    );

    // Verify platform-bucketed JSON preserves other OS buckets and legacy arrays still load.
    let saved_json: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(saved_json["app rules"].is_object());
    assert_eq!(
        saved_json["app rules"][if cfg!(target_os = "macos") {
            "windows"
        } else {
            "macos"
        }][0]["pattern"],
        "com.apple.Preview"
    );
    let (legacy, legacy_warnings) = Settings::from_value(&json!({
        "app rules": [{ "pattern": "notepad.exe", "mode": "disabled" }]
    }));
    assert!(legacy_warnings.is_empty());
    assert_eq!(legacy.app_rules.len(), 1);
    assert_eq!(legacy.app_rules[0].pattern, "notepad.exe");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_corrupt_file_is_moved_aside_rather_than_deleted() {
    let dir = std::env::temp_dir().join("mioclip-settings-corrupt");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let path = dir.join("settings.json");
    std::fs::write(&path, "{ not json").expect("write");

    let (settings, warnings) = Settings::load(&path);
    assert_eq!(settings, Settings::default());
    assert_eq!(warnings.len(), 1);
    assert!(dir.join("settings.json.bad").is_file());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_remove_extension() {
    let mut settings = Settings::default();
    let id = "com.test.ext";
    settings.extension_order.push(id.into());
    settings.disabled_extensions.push(id.into());
    settings
        .extension_options
        .insert(id.into(), [("key".into(), "val".into())].into());
    settings
        .secret_extension_options
        .insert(id.into(), [("token".into(), "sk-1".into())].into());
    settings
        .local_extension_options
        .insert(id.into(), [("path".into(), r"C:\app.exe".into())].into());
    settings
        .extension_sources
        .insert(id.into(), "https://example.com".into());
    settings
        .extension_icons
        .insert(id.into(), "translate".into());

    settings.remove_extension(id);

    assert!(!settings.extension_order.contains(&id.to_string()));
    assert!(!settings.disabled_extensions.contains(&id.to_string()));
    assert!(!settings.extension_options.contains_key(id));
    assert!(!settings.secret_extension_options.contains_key(id));
    assert!(!settings.local_extension_options.contains_key(id));
    assert!(!settings.extension_sources.contains_key(id));
    assert!(!settings.extension_icons.contains_key(id));
}

#[test]
fn extension_folders_round_trip_and_cleanup_on_remove() {
    let mut settings = Settings::default();
    settings.extension_folders.push(ExtensionFolder {
        id: "mioclip.folder.1".into(),
        name: "Tools".into(),
        icon: Some("wrench".into()),
        items: vec!["com.test.a".into(), "com.test.b".into()],
    });

    let synced = settings.sync_value();
    assert_eq!(synced["extension folders"].as_array().unwrap().len(), 1);
    let (reloaded, warnings) = Settings::from_value(&synced);
    assert!(warnings.is_empty());
    assert_eq!(reloaded.extension_folders, settings.extension_folders);

    // Missing key stays backward compatible (empty vec).
    let (legacy, leg_warnings) = Settings::from_value(&json!({ "version": 1 }));
    assert!(leg_warnings.is_empty());
    assert!(legacy.extension_folders.is_empty());

    let mut cleaned = reloaded;
    cleaned.remove_extension("com.test.a");
    assert_eq!(cleaned.extension_folders[0].items, vec!["com.test.b"]);
}

#[test]
fn click_feedback_serializes_as_integer_enum_and_validates() {
    let def = Settings::default();
    assert_eq!(def.click_feedback, ClickFeedback::Capsule);
    assert_eq!(def.click_feedback.as_u8(), 1);
    assert_eq!(def.to_value()["click feedback"], json!(1));
    assert_eq!(def.sync_value()["click feedback"], json!(1));

    let (off, off_warnings) = Settings::from_value(&json!({ "click feedback": 0 }));
    assert_eq!(off.click_feedback, ClickFeedback::Off);
    assert!(off_warnings.is_empty());
    assert_eq!(off.to_value()["click feedback"], json!(0));

    let (capsule, cap_warnings) = Settings::from_value(&json!({ "click feedback": 1 }));
    assert_eq!(capsule.click_feedback, ClickFeedback::Capsule);
    assert!(cap_warnings.is_empty());

    let (bad_num, bad_num_warnings) = Settings::from_value(&json!({ "click feedback": 99 }));
    assert_eq!(bad_num.click_feedback, ClickFeedback::Capsule);
    assert_eq!(bad_num_warnings.len(), 1);

    let (bad_type, bad_type_warnings) =
        Settings::from_value(&json!({ "click feedback": "capsule" }));
    assert_eq!(bad_type.click_feedback, ClickFeedback::Capsule);
    assert_eq!(bad_type_warnings.len(), 1);
}

#[test]
fn cloud_provider_serializes_as_integer_enum_in_locals() {
    let def = Settings::default();
    assert_eq!(def.cloud_provider, CloudProvider::WebDav);
    assert_eq!(def.local_value()["cloud provider"], json!(0));
    assert!(def.sync_value().get("cloud provider").is_none());

    let (s3, w1) = Settings::from_value(&json!({ "cloud provider": 1 }));
    assert_eq!(s3.cloud_provider, CloudProvider::S3);
    assert!(w1.is_empty());
    assert_eq!(s3.local_value()["cloud provider"], json!(1));

    let (bad_num, w2) = Settings::from_value(&json!({ "cloud provider": 9 }));
    assert_eq!(bad_num.cloud_provider, CloudProvider::WebDav);
    assert_eq!(w2.len(), 1);

    let (bad_str, w3) = Settings::from_value(&json!({ "cloud provider": "s3" }));
    assert_eq!(bad_str.cloud_provider, CloudProvider::WebDav);
    assert_eq!(w3.len(), 1);
}

#[test]
fn tooltip_speed_serializes_as_integer_enum_and_syncs() {
    let def = Settings::default();
    assert_eq!(def.tooltip_speed, TooltipSpeed::Slow);
    assert_eq!(def.tooltip_speed.as_u8(), 3);
    assert_eq!(def.tooltip_speed.delay_ms(), Some(1200.0));
    assert_eq!(def.to_value()["tooltip speed"], json!(3));
    assert_eq!(def.sync_value()["tooltip speed"], json!(3));

    assert_eq!(TooltipSpeed::Off.delay_ms(), None);
    assert_eq!(TooltipSpeed::Fast.delay_ms(), Some(300.0));
    assert_eq!(TooltipSpeed::Normal.delay_ms(), Some(600.0));
    assert_eq!(TooltipSpeed::Slow.delay_ms(), Some(1200.0));

    for (raw, expected) in [
        (0, TooltipSpeed::Off),
        (1, TooltipSpeed::Fast),
        (2, TooltipSpeed::Normal),
        (3, TooltipSpeed::Slow),
    ] {
        let (s, w) = Settings::from_value(&json!({ "tooltip speed": raw }));
        assert_eq!(s.tooltip_speed, expected);
        assert!(w.is_empty());
        assert_eq!(s.to_value()["tooltip speed"], json!(raw));
    }

    let (bad_num, w1) = Settings::from_value(&json!({ "tooltip speed": 9 }));
    assert_eq!(bad_num.tooltip_speed, TooltipSpeed::Slow);
    assert_eq!(w1.len(), 1);

    let (bad_str, w2) = Settings::from_value(&json!({ "tooltip speed": "slow" }));
    assert_eq!(bad_str.tooltip_speed, TooltipSpeed::Slow);
    assert_eq!(w2.len(), 1);
}

#[test]
fn ui_scale_serializes_as_integer_enum_in_locals() {
    let def = Settings::default();
    assert_eq!(def.ui_scale, UiScale::Scale100);
    assert_eq!(def.ui_scale.as_u8(), 0);
    assert_eq!(def.ui_scale.factor(), 1.0);
    assert_eq!(def.to_value()["ui scale"], json!(0));
    assert!(def.sync_value().get("ui scale").is_none());
    assert_eq!(def.local_value()["ui scale"], json!(0));

    for (raw, expected, factor) in [
        (0, UiScale::Scale100, 1.0),
        (1, UiScale::Scale110, 1.1),
        (2, UiScale::Scale120, 1.2),
        (3, UiScale::Scale130, 1.3),
        (4, UiScale::Scale140, 1.4),
        (5, UiScale::Scale150, 1.5),
    ] {
        assert_eq!(expected.factor(), factor);
        assert_eq!(UiScale::factor_for_u8(raw), factor);
        let (s, w) = Settings::from_value(&json!({ "ui scale": raw }));
        assert_eq!(s.ui_scale, expected);
        assert!(w.is_empty());
        assert!(s.sync_value().get("ui scale").is_none());
        assert_eq!(s.local_value()["ui scale"], json!(raw));
    }

    let dir = std::env::temp_dir().join("mioclip-settings-ui-scale-local");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.json");
    let saved = Settings {
        ui_scale: UiScale::Scale150,
        ..Settings::default()
    };
    saved.save(&path).unwrap();
    let local_raw: Value =
        serde_json::from_slice(&std::fs::read(Settings::locals_path(&path)).unwrap()).unwrap();
    assert_eq!(local_raw["ui scale"], json!(5));
    let (reloaded, w) = Settings::load(&path);
    assert_eq!(reloaded.ui_scale, UiScale::Scale150);
    assert!(w.is_empty());
    let _ = std::fs::remove_dir_all(&dir);

    let (bad_num, w1) = Settings::from_value(&json!({ "ui scale": 9 }));
    assert_eq!(bad_num.ui_scale, UiScale::Scale100);
    assert_eq!(w1.len(), 1);
    assert_eq!(UiScale::factor_for_u8(9), 1.0);

    let (bad_str, w2) = Settings::from_value(&json!({ "ui scale": "150%" }));
    assert_eq!(bad_str.ui_scale, UiScale::Scale100);
    assert_eq!(w2.len(), 1);
}

#[test]
fn bar_size_serializes_as_integer_enum_in_locals() {
    let def = Settings::default();
    assert_eq!(def.bar_size, BarSize::Normal);
    assert_eq!(def.bar_size.as_u8(), 1);
    assert_eq!(def.bar_size.height_px(), 40.0);
    assert_eq!(def.to_value()["bar size"], json!(1));
    assert!(def.sync_value().get("bar size").is_none());
    assert_eq!(def.local_value()["bar size"], json!(1));

    for (raw, expected, h) in [
        (0, BarSize::Compact, 36.0),
        (1, BarSize::Normal, 40.0),
        (2, BarSize::Large, 44.0),
        (3, BarSize::ExtraLarge, 48.0),
    ] {
        assert_eq!(expected.height_px(), h);
        let (s, w) = Settings::from_value(&json!({ "bar size": raw }));
        assert_eq!(s.bar_size, expected);
        assert!(w.is_empty());
        assert_eq!(s.to_value()["bar size"], json!(raw));
        assert!(s.sync_value().get("bar size").is_none());
        assert_eq!(s.local_value()["bar size"], json!(raw));
    }

    let dir = std::env::temp_dir().join("mioclip-settings-bar-size-local");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.json");
    let saved = Settings {
        bar_size: BarSize::ExtraLarge,
        ..Settings::default()
    };
    saved.save(&path).unwrap();
    let local_raw: Value =
        serde_json::from_slice(&std::fs::read(Settings::locals_path(&path)).unwrap()).unwrap();
    assert_eq!(local_raw["bar size"], json!(3));
    let (reloaded, w) = Settings::load(&path);
    assert_eq!(reloaded.bar_size, BarSize::ExtraLarge);
    assert!(w.is_empty());
    let _ = std::fs::remove_dir_all(&dir);

    let (bad_num, w1) = Settings::from_value(&json!({ "bar size": 9 }));
    assert_eq!(bad_num.bar_size, BarSize::Normal);
    assert_eq!(w1.len(), 1);

    let (bad_str, w2) = Settings::from_value(&json!({ "bar size": "large" }));
    assert_eq!(bad_str.bar_size, BarSize::Normal);
    assert_eq!(w2.len(), 1);
}

#[test]
fn tools_bar_size_serializes_independently_in_locals() {
    let def = Settings::default();
    assert_eq!(def.tools_bar_size, BarSize::Normal);
    assert_eq!(def.to_value()["tools bar size"], json!(1));
    assert!(def.sync_value().get("tools bar size").is_none());
    assert_eq!(def.local_value()["tools bar size"], json!(1));

    let (parsed, w) = Settings::from_value(&json!({ "bar size": 0, "tools bar size": 3 }));
    assert!(w.is_empty());
    assert_eq!(parsed.bar_size, BarSize::Compact);
    assert_eq!(parsed.tools_bar_size, BarSize::ExtraLarge);

    let dir = std::env::temp_dir().join("mioclip-settings-tools-bar-size-local");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.json");
    let saved = Settings {
        bar_size: BarSize::Compact,
        tools_bar_size: BarSize::Large,
        ..Settings::default()
    };
    saved.save(&path).unwrap();
    let local_raw: Value =
        serde_json::from_slice(&std::fs::read(Settings::locals_path(&path)).unwrap()).unwrap();
    assert_eq!(local_raw["bar size"], json!(0));
    assert_eq!(local_raw["tools bar size"], json!(2));
    let shared_raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(shared_raw.get("tools bar size").is_none());
    let (reloaded, rw) = Settings::load(&path);
    assert!(rw.is_empty());
    assert_eq!(reloaded.bar_size, BarSize::Compact);
    assert_eq!(reloaded.tools_bar_size, BarSize::Large);
    let _ = std::fs::remove_dir_all(&dir);

    let (bad_num, w1) = Settings::from_value(&json!({ "tools bar size": 9 }));
    assert_eq!(bad_num.tools_bar_size, BarSize::Normal);
    assert_eq!(w1.len(), 1);

    let (bad_str, w2) = Settings::from_value(&json!({ "tools bar size": "large" }));
    assert_eq!(bad_str.tools_bar_size, BarSize::Normal);
    assert_eq!(w2.len(), 1);
}

#[test]
fn bar_offset_and_offset_x_serialize_in_locals() {
    let def = Settings::default();
    assert_eq!(def.bar_offset, 0);
    assert_eq!(def.bar_offset_x, 0);
    assert!(def.sync_value().get("bar offset").is_none());
    assert!(def.sync_value().get("bar offset x").is_none());
    assert_eq!(def.local_value()["bar offset"], json!(0));
    assert_eq!(def.local_value()["bar offset x"], json!(0));

    let (ox, wox) = Settings::from_value(&json!({ "bar offset x": -24 }));
    assert_eq!(ox.bar_offset_x, -24);
    assert!(wox.is_empty());

    let (bad_ox, wbox) = Settings::from_value(&json!({ "bar offset x": 999 }));
    assert_eq!(bad_ox.bar_offset_x, 0);
    assert_eq!(wbox.len(), 1);
}

#[test]
fn migrates_v020_bar_display_keys_from_settings_to_locals_once() {
    let dir = std::env::temp_dir().join("mioclip-settings-migrate-v020");
    let _ = std::fs::remove_dir_all(&dir);
    let local_dir = dir.join("local");
    std::fs::create_dir_all(&local_dir).unwrap();
    let path = dir.join("settings.json");
    let locals_path = Settings::locals_path(&path);
    let secrets_path = Settings::secrets_path(&path);

    std::fs::write(
        &path,
        serde_json::to_string_pretty(&json!({
            "version": 1,
            "bar size": 2,
            "bar offset": 16,
            "bar offset x": -12,
            "language": 1
        }))
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &locals_path,
        serde_json::to_string_pretty(&json!({ "theme": 1 })).unwrap(),
    )
    .unwrap();
    std::fs::write(
        &secrets_path,
        serde_json::to_string_pretty(&json!({ "demo": { "token": "keep-me" } })).unwrap(),
    )
    .unwrap();

    let (loaded, warnings) = Settings::load(&path);
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(loaded.bar_size, BarSize::Large);
    assert_eq!(loaded.bar_offset, 16);
    assert_eq!(loaded.bar_offset_x, -12);
    assert_eq!(loaded.theme, 1);
    assert_eq!(loaded.secret_extension_options["demo"]["token"], "keep-me");

    let saved_local: Value = serde_json::from_slice(&std::fs::read(&locals_path).unwrap()).unwrap();
    assert_eq!(saved_local["bar size"], json!(2));
    assert_eq!(saved_local["bar offset"], json!(16));
    assert_eq!(saved_local["bar offset x"], json!(-12));

    let saved_shared: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(saved_shared.get("bar size").is_none());
    assert!(saved_shared.get("bar offset").is_none());
    assert!(saved_shared.get("bar offset x").is_none());

    let saved_secrets: Value =
        serde_json::from_slice(&std::fs::read(&secrets_path).unwrap()).unwrap();
    assert_eq!(saved_secrets["demo"]["token"], "keep-me");

    // A stale v0.2.0 settings.json must NOT overwrite already-migrated local values.
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&json!({
            "version": 1,
            "bar size": 0,
            "bar offset": 5,
            "bar offset x": 9
        }))
        .unwrap(),
    )
    .unwrap();
    let (reloaded, w2) = Settings::load(&path);
    assert!(w2.is_empty());
    assert_eq!(reloaded.bar_size, BarSize::Large);
    assert_eq!(reloaded.bar_offset, 16);
    assert_eq!(reloaded.bar_offset_x, -12);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clean_serialization_omits_empty_option_maps_and_default_folder_icon() {
    let mut prefs = Settings::default();
    prefs
        .extension_options
        .insert("ext.empty".into(), Default::default());
    prefs
        .extension_options
        .insert("ext.keep".into(), [("k".into(), "v".into())].into());
    prefs
        .local_extension_options
        .insert("ext.local_empty".into(), Default::default());
    prefs
        .secret_extension_options
        .insert("ext.secret_empty".into(), Default::default());
    prefs.secret_extension_options.insert(
        "ext.secret_keep".into(),
        [("token".into(), "abc".into())].into(),
    );
    prefs.extension_folders = vec![
        ExtensionFolder {
            id: "mioclip.folder.default".into(),
            name: "Default".into(),
            icon: None,
            items: vec![],
        },
        ExtensionFolder {
            id: "mioclip.folder.custom".into(),
            name: "Custom".into(),
            icon: Some("iconify:solar:translate-bold".into()),
            items: vec![],
        },
    ];

    let sync = prefs.to_value();
    assert!(sync["extension options"].get("ext.empty").is_none());
    assert_eq!(sync["extension options"]["ext.keep"]["k"], "v");
    assert!(
        sync["local extension options"]
            .as_object()
            .unwrap()
            .is_empty()
    );
    assert!(sync["extension folders"][0].get("icon").is_none());
    assert_eq!(
        sync["extension folders"][1]["icon"],
        "iconify:solar:translate-bold"
    );

    let secrets = prefs.secret_value();
    assert!(secrets.get("ext.secret_empty").is_none());
    assert_eq!(secrets["ext.secret_keep"]["token"], "abc");
}

#[test]
fn from_value_deduplicates_order_and_disabled_lists() {
    let (parsed, warnings) = Settings::from_value(&json!({
        "extension order": ["a", "b", "a", "c", "b"],
        "disabled extensions": ["x", "x", "y"]
    }));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(parsed.extension_order, vec!["a", "b", "c"]);
    assert_eq!(parsed.disabled_extensions, vec!["x", "y"]);
}

#[test]
fn extension_position_modes_stay_local_and_canonicalize() {
    let (parsed, warnings) = Settings::from_value(&json!({
        "extension position modes": {
            "ext.clip": "perscreen",
            "ext.todo": "remember",
            "ext.bad": "invalid"
        }
    }));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        parsed
            .extension_position_modes
            .get("ext.clip")
            .map(String::as_str),
        Some("perScreen")
    );
    assert_eq!(
        parsed
            .extension_position_modes
            .get("ext.todo")
            .map(String::as_str),
        Some("remember")
    );
    assert!(!parsed.extension_position_modes.contains_key("ext.bad"));

    let sync = parsed.sync_value();
    assert!(sync.get("extension position modes").is_none());
    let local = parsed.local_value();
    assert_eq!(local["extension position modes"]["ext.clip"], "perScreen");
}

#[test]
fn disabled_commands_and_tools_hotkey_persistence_and_cleanup() {
    let defaults = Settings::default();
    assert_eq!(defaults.hotkey, "Ctrl+Alt+Q");
    assert!(defaults.tools_hotkey.is_empty());
    assert!(defaults.clipboard_hotkey.is_empty());

    let (mut parsed, warnings) = Settings::from_value(&json!({
        "disabled commands": ["ext.a#cmd1", "ext.a#cmd1", "ext.b#cmd2"],
        "command hotkeys": {
            "ext.a#cmd1": "Ctrl+Alt+1",
            "ext.b#cmd2": "Ctrl+Alt+2",
            "ext.legacy": "Ctrl+Alt+9",
            "ext.empty#": "Ctrl+Alt+0",
            "#cmd": "Ctrl+Alt+8"
        },
        "command icons": {
            "ext.a#cmd1": "star",
            "ext.b#cmd2": "iconify:lucide:zap",
            "ext.legacy": "trash",
            "ext.empty#": "x",
            "#cmd": "x"
        },
        "tools hotkey": "Alt+Space",
        "clipboard hotkey": "Ctrl+Alt+V"
    }));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        parsed.disabled_commands,
        vec!["ext.a#cmd1".to_owned(), "ext.b#cmd2".to_owned()]
    );
    assert!(parsed.is_command_disabled("ext.a", "cmd1"));
    assert!(!parsed.is_command_disabled("ext.a", "cmd2"));
    assert_eq!(parsed.command_hotkeys.len(), 2);
    assert_eq!(
        parsed.command_hotkeys.get("ext.a#cmd1").map(String::as_str),
        Some("Ctrl+Alt+1")
    );
    assert_eq!(
        parsed.command_hotkeys.get("ext.b#cmd2").map(String::as_str),
        Some("Ctrl+Alt+2")
    );
    assert_eq!(parsed.tools_hotkey, "Alt+Space");
    assert_eq!(parsed.clipboard_hotkey, "Ctrl+Alt+V");
    assert_eq!(parsed.command_icons.len(), 2);
    assert_eq!(
        parsed.command_icons.get("ext.a#cmd1").map(String::as_str),
        Some("star")
    );
    assert_eq!(
        parsed.command_icons.get("ext.b#cmd2").map(String::as_str),
        Some("iconify:lucide:zap")
    );

    let sync = parsed.sync_value();
    assert_eq!(
        sync["disabled commands"],
        json!(["ext.a#cmd1", "ext.b#cmd2"])
    );
    assert_eq!(sync["command icons"]["ext.a#cmd1"], "star");
    assert!(sync.get("command hotkeys").is_none());
    assert!(sync.get("tools hotkey").is_none());
    assert!(sync.get("clipboard hotkey").is_none());

    let local = parsed.local_value();
    assert_eq!(local["command hotkeys"]["ext.a#cmd1"], "Ctrl+Alt+1");
    assert_eq!(local["tools hotkey"], "Alt+Space");
    assert_eq!(local["clipboard hotkey"], "Ctrl+Alt+V");

    parsed.remove_extension("ext.a");
    assert_eq!(parsed.disabled_commands, vec!["ext.b#cmd2".to_owned()]);
    assert!(!parsed.command_hotkeys.contains_key("ext.a#cmd1"));
    assert!(parsed.command_hotkeys.contains_key("ext.b#cmd2"));
    assert!(!parsed.command_icons.contains_key("ext.a#cmd1"));
    assert!(parsed.command_icons.contains_key("ext.b#cmd2"));
}

#[test]
fn enabled_commands_override_round_trip_cleanup_and_truth_table() {
    let (mut parsed, warnings) = Settings::from_value(&json!({
        "disabled commands": ["ext.a#off_by_user"],
        "enabled commands": ["ext.a#opt_in", "ext.a#opt_in", "ext.b#opt_in"],
    }));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        parsed.enabled_commands,
        vec!["ext.a#opt_in".to_owned(), "ext.b#opt_in".to_owned()]
    );
    assert!(parsed.is_command_enabled("ext.a", "default_on", true));
    assert!(!parsed.is_command_enabled("ext.a", "default_off", false));
    assert!(parsed.is_command_enabled("ext.a", "opt_in", false));
    assert!(!parsed.is_command_enabled("ext.a", "off_by_user", true));

    let sync = parsed.sync_value();
    assert_eq!(
        sync["enabled commands"],
        json!(["ext.a#opt_in", "ext.b#opt_in"])
    );

    parsed.remove_extension("ext.a");
    assert_eq!(parsed.enabled_commands, vec!["ext.b#opt_in".to_owned()]);
    assert!(
        Settings::default()
            .sync_value()
            .get("enabled commands")
            .is_none()
    );
}

#[test]
fn tools_extra_trigger_is_local_int_enum_and_tools_rules_round_trip_per_os() {
    let def = Settings::default();
    assert_eq!(def.tools_extra_trigger, ToolsExtraTrigger::MiddleButtonHold);
    assert_eq!(def.tools_extra_trigger.as_u8(), 1);
    assert!(def.sync_value().get("tools extra trigger").is_none());
    assert_eq!(def.local_value()["tools extra trigger"], json!(1));

    let (off, warnings) = Settings::from_value(&json!({ "tools extra trigger": 0 }));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(off.tools_extra_trigger, ToolsExtraTrigger::Off);

    let (bad, bad_warnings) = Settings::from_value(&json!({ "tools extra trigger": 9 }));
    assert_eq!(bad.tools_extra_trigger, ToolsExtraTrigger::MiddleButtonHold);
    assert_eq!(bad_warnings.len(), 1);

    assert_eq!(
        def.tools_middle_hold_sensitivity,
        ToolsMiddleHoldSensitivity::Normal
    );
    assert_eq!(def.tools_middle_hold_sensitivity.as_u8(), 1);
    assert_eq!(ToolsMiddleHoldSensitivity::Strict.drift_dip(), 6);
    assert_eq!(ToolsMiddleHoldSensitivity::Normal.drift_dip(), 10);
    assert_eq!(ToolsMiddleHoldSensitivity::Relaxed.drift_dip(), 16);
    assert!(
        def.sync_value()
            .get("tools middle hold sensitivity")
            .is_none()
    );
    assert_eq!(def.local_value()["tools middle hold sensitivity"], json!(1));

    let (strict, s_warn) = Settings::from_value(&json!({ "tools middle hold sensitivity": 0 }));
    assert!(s_warn.is_empty(), "{s_warn:?}");
    assert_eq!(
        strict.tools_middle_hold_sensitivity,
        ToolsMiddleHoldSensitivity::Strict
    );

    let (relaxed, r_warn) = Settings::from_value(&json!({ "tools middle hold sensitivity": 2 }));
    assert!(r_warn.is_empty(), "{r_warn:?}");
    assert_eq!(
        relaxed.tools_middle_hold_sensitivity,
        ToolsMiddleHoldSensitivity::Relaxed
    );

    let (bad_s, bad_s_warn) = Settings::from_value(&json!({ "tools middle hold sensitivity": 99 }));
    assert_eq!(
        bad_s.tools_middle_hold_sensitivity,
        ToolsMiddleHoldSensitivity::Normal
    );
    assert_eq!(bad_s_warn.len(), 1);

    let dir = std::env::temp_dir().join("mioclip-settings-tools-rules-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.json");

    let s = Settings {
        tools_extra_trigger: ToolsExtraTrigger::Off,
        tools_middle_hold_sensitivity: ToolsMiddleHoldSensitivity::Relaxed,
        tools_rules: vec![
            mioclip_core::ToolsBarRule::disable_extra("blender.exe"),
            mioclip_core::ToolsBarRule::disable_all("*game*"),
        ],
        ..Default::default()
    };
    s.save(&path).unwrap();

    // Sync JSON carries tools rules, NOT tools extra trigger or sensitivity.
    let sync_raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(sync_raw.get("tools extra trigger").is_none());
    assert!(sync_raw.get("tools middle hold sensitivity").is_none());
    assert!(sync_raw.get("tools rules").is_some());

    // Local JSON carries tools extra trigger and sensitivity.
    let local_raw: Value =
        serde_json::from_slice(&std::fs::read(Settings::locals_path(&path)).unwrap()).unwrap();
    assert_eq!(local_raw["tools extra trigger"], json!(0));
    assert_eq!(local_raw["tools middle hold sensitivity"], json!(2));

    let (reloaded, w) = Settings::load(&path);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(reloaded.tools_extra_trigger, ToolsExtraTrigger::Off);
    assert_eq!(
        reloaded.tools_middle_hold_sensitivity,
        ToolsMiddleHoldSensitivity::Relaxed
    );
    assert_eq!(reloaded.tools_rules, s.tools_rules);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn onboarding_version_is_local_int_and_round_trips() {
    let def = Settings::default();
    assert_eq!(def.onboarding_version, 0);
    assert!(def.sync_value().get("onboarding version").is_none());
    assert_eq!(def.local_value()["onboarding version"], json!(0));

    let (v2, w) = Settings::from_value(&json!({ "onboarding version": 2 }));
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(v2.onboarding_version, 2);

    let (bad, bw) = Settings::from_value(&json!({ "onboarding version": "yes" }));
    assert_eq!(bad.onboarding_version, 0);
    assert_eq!(bw.len(), 1);

    let dir = std::env::temp_dir().join("mioclip-settings-onboarding-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.json");

    let s = Settings {
        onboarding_version: CURRENT_ONBOARDING_VERSION,
        ..Default::default()
    };
    s.save(&path).unwrap();

    let sync_raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(sync_raw.get("onboarding version").is_none());
    let local_raw: Value =
        serde_json::from_slice(&std::fs::read(Settings::locals_path(&path)).unwrap()).unwrap();
    assert_eq!(
        local_raw["onboarding version"],
        json!(CURRENT_ONBOARDING_VERSION)
    );

    let (reloaded, rw) = Settings::load(&path);
    assert!(rw.is_empty(), "{rw:?}");
    assert_eq!(reloaded.onboarding_version, CURRENT_ONBOARDING_VERSION);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tools_order_and_tools_folders_sync_round_trip_and_cleanup_on_remove() {
    let dir = std::env::temp_dir().join("mioclip-settings-tools-layout-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("settings.json");

    let mut s = Settings {
        tools_order: vec![
            "ext.a#open".into(),
            "mioclip.tools.folder.1".into(),
            "ext.b#run".into(),
        ],
        tools_folders: vec![ExtensionFolder {
            id: "mioclip.tools.folder.1".into(),
            name: "Tools".into(),
            items: vec!["ext.a#aux".into(), "ext.c#open".into()],
            icon: Some("folder".into()),
        }],
        ..Default::default()
    };
    s.save(&path).unwrap();

    let sync_raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(sync_raw.get("tools order").is_some());
    assert!(sync_raw.get("tools folders").is_some());

    let (reloaded, w) = Settings::load(&path);
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(reloaded.tools_order, s.tools_order);
    assert_eq!(reloaded.tools_folders, s.tools_folders);

    s.remove_extension("ext.a");
    assert_eq!(
        s.tools_order,
        vec!["mioclip.tools.folder.1".to_owned(), "ext.b#run".to_owned()]
    );
    assert_eq!(s.tools_folders[0].items, vec!["ext.c#open".to_owned()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn language_code_validates_syncs_and_omits_when_empty() {
    let def = Settings::default();
    assert_eq!(def.language_code, None);
    assert_eq!(def.effective_language(), "auto");
    assert!(def.to_value().get("language code").is_none());

    let (zh, w_zh) = Settings::from_value(&json!({ "language": 1 }));
    assert!(w_zh.is_empty());
    assert_eq!(zh.effective_language(), "zh-CN");

    let (en, w_en) = Settings::from_value(&json!({ "language": 2 }));
    assert!(w_en.is_empty());
    assert_eq!(en.effective_language(), "en");

    let (de, w_de) = Settings::from_value(&json!({ "language": 0, "language code": " de " }));
    assert!(w_de.is_empty(), "{w_de:?}");
    assert_eq!(de.language_code.as_deref(), Some("de"));
    assert_eq!(de.effective_language(), "de");
    assert_eq!(de.to_value()["language code"], json!("de"));
    assert_eq!(de.sync_value()["language code"], json!("de"));
    assert!(de.local_value().get("language code").is_none());

    let combined = Settings::combine(
        json!({ "language": 0, "language code": "de" }),
        json!({ "language code": "fr" }),
    );
    assert_eq!(combined["language code"], json!("de"));

    let (empty, w_empty) = Settings::from_value(&json!({ "language code": "   " }));
    assert!(w_empty.is_empty());
    assert_eq!(empty.language_code, None);

    for bad in [
        "../de",
        "a/b",
        r"a\b",
        "de..ch",
        "de fr",
        "x".repeat(65).as_str(),
    ] {
        let (s, w) = Settings::from_value(&json!({ "language code": bad }));
        assert_eq!(s.language_code, None, "should reject {bad:?}");
        assert_eq!(w.len(), 1, "should warn for {bad:?}");
    }

    let (bad_type, w_type) = Settings::from_value(&json!({ "language code": 42 }));
    assert_eq!(bad_type.language_code, None);
    assert_eq!(w_type.len(), 1);
}

#[test]
fn submenu_layout_serializes_in_sync_and_falls_back_on_invalid() {
    let def = Settings::default();
    assert_eq!(def.submenu_layout, SubmenuLayout::Horizontal);
    assert_eq!(def.submenu_layout.as_u8(), 0);
    assert_eq!(def.to_value()["submenu layout"], json!(0));
    assert_eq!(def.sync_value()["submenu layout"], json!(0));

    let (vert, w_ok) = Settings::from_value(&json!({ "submenu layout": 1 }));
    assert_eq!(vert.submenu_layout, SubmenuLayout::Vertical);
    assert!(w_ok.is_empty());
    assert_eq!(vert.sync_value()["submenu layout"], json!(1));

    let (bad_num, w_num) = Settings::from_value(&json!({ "submenu layout": 9 }));
    assert_eq!(bad_num.submenu_layout, SubmenuLayout::Horizontal);
    assert_eq!(w_num.len(), 1);

    let (bad_str, w_str) = Settings::from_value(&json!({ "submenu layout": "vertical" }));
    assert_eq!(bad_str.submenu_layout, SubmenuLayout::Horizontal);
    assert_eq!(w_str.len(), 1);
}
