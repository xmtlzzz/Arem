use std::path::Path;

use arem_core::{AremConfig, BehaviorConfig};

use super::acceleration::{
    CUSTOM_FIRST_BUILTINS, builtin_enabled, custom_extension_input, parse_extension_tokens,
    parse_popup_extensions, popup_extension_input, replace_custom_extensions, toggle_builtin_token,
};
use super::import::{convert_nss_source, nss_summary_text, nss_warning_text};
use super::{NativeRendererMode, NssReport, Settings, Text, UiLocale, renderer_options};

#[test]
fn renderer_options_are_bilingual_and_cover_every_mode() {
    for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
        let options = renderer_options(locale);
        assert_eq!(options[0].0, NativeRendererMode::Off);
        assert_eq!(options[1].0, NativeRendererMode::TrialLocalFiles);
        assert_eq!(options[2].0, NativeRendererMode::Enabled);
        for (_, label) in options {
            assert!(!label.trim().is_empty());
        }
    }
    for text in [
        Text::MenuRenderer,
        Text::MenuRendererDesc,
        Text::RendererGpui,
        Text::RendererWin32Trial,
        Text::RendererWin32Native,
    ] {
        assert_ne!(text.get(UiLocale::ZhCn), text.get(UiLocale::EnUs));
    }
    let english = renderer_options(UiLocale::EnUs);
    assert_eq!(english[0].1, "GPUI compatibility");
    assert_eq!(english[1].1, "Win32 trial");
    assert_eq!(english[2].1, "Win32 native");
}

#[test]
fn renderer_mode_round_trips_through_the_draft_toml() {
    for mode in [
        NativeRendererMode::Off,
        NativeRendererMode::TrialLocalFiles,
        NativeRendererMode::Enabled,
    ] {
        let mut settings = Settings::default();
        settings.core.behavior.native_renderer = mode;
        let text = settings.core.to_toml_pretty().unwrap();
        let parsed = arem_core::AremConfig::from_toml_str(&text).unwrap();
        assert_eq!(parsed.behavior.native_renderer, mode);
    }
}

#[test]
fn builtin_tokens_detect_and_toggle_without_touching_custom_entries() {
    assert_eq!(
        CUSTOM_FIRST_BUILTINS
            .iter()
            .map(|(token, _, _)| *token)
            .collect::<Vec<_>>(),
        [
            ":documents",
            ":images",
            ":archives",
            ":folders",
            ":multi",
            ":slow"
        ]
    );

    let mut entries: Vec<String> = Vec::new();
    for (token, _, _) in CUSTOM_FIRST_BUILTINS {
        assert!(!builtin_enabled(&entries, token));
        entries = toggle_builtin_token(&entries, token, true);
        assert!(builtin_enabled(&entries, token));
    }
    assert_eq!(entries.len(), 6);
    for (token, _, _) in CUSTOM_FIRST_BUILTINS {
        assert!(builtin_enabled(&entries, token), "{token}");
    }

    // Disabling one keeps the other built-ins plus hand-written extensions
    // and unknown :tokens.
    entries.push(" .TXT ".into());
    entries.push("md".into());
    entries.push(":Custom".into());
    let next = toggle_builtin_token(&entries, ":images", false);
    assert!(!builtin_enabled(&next, ":images"));
    for token in [":documents", ":archives", ":folders", ":multi", ":slow"] {
        assert!(builtin_enabled(&next, token), "{token}");
    }
    assert!(next.iter().any(|entry| entry == ".TXT"));
    assert!(next.iter().any(|entry| entry == "md"));
    assert!(next.iter().any(|entry| entry == ":Custom"));

    // Detection and canonical storage are trimmed and case-insensitive.
    let mixed = vec![" :IMAGES ".into(), ".PNG".into(), ":custom".into()];
    assert!(builtin_enabled(&mixed, ":images"));
    let disabled = toggle_builtin_token(&mixed, ":IMAGES", false);
    assert_eq!(disabled, [":custom", ".PNG"]);
    let enabled = toggle_builtin_token(&disabled, ":IMAGES", true);
    assert_eq!(enabled, [":custom", ":images", ".PNG"]);
    let removed_unknown = toggle_builtin_token(&enabled, ":Custom", false);
    assert_eq!(removed_unknown, [":images", ".PNG"]);
}

#[test]
fn custom_extensions_parse_and_dedupe_leading_dots_case_and_delimiters() {
    assert_eq!(
        parse_extension_tokens(" .TXT, txt; MD\nmd\tPng，.JPG；zip "),
        ["txt", "md", "png", "jpg", "zip"]
    );
    assert_eq!(
        parse_extension_tokens("..TXT; .Md ， PDF"),
        ["txt", "md", "pdf"]
    );
    assert_eq!(parse_extension_tokens("Ä, ä, ß"), ["ä", "ß"]);
    assert!(parse_extension_tokens(" , ; \n\t . ").is_empty());
    assert!(parse_extension_tokens("*.exe, t?t, data.tar.gz, a/b").is_empty());
    assert_eq!(
        parse_popup_extensions(".PDF, PNG; 12345678901234567, bad*, ok_ext-2"),
        ["pdf", "png", "ok_ext-2"]
    );
    assert_eq!(
        custom_extension_input(&[
            ":documents".into(),
            ":multi".into(),
            ".TXT".into(),
            ":custom".into(),
            "MD".into(),
            "txt".into(),
        ]),
        "txt, md"
    );
    assert_eq!(
        popup_extension_input(&[".TXT".into(), "md".into(), "TXT".into()]),
        "txt, md"
    );
}

#[test]
fn editing_custom_extensions_preserves_builtin_and_unknown_tokens() {
    let current = vec![
        ":DOCUMENTS".to_owned(),
        "old".to_owned(),
        ":custom".to_owned(),
        ".TXT".to_owned(),
        ":multi".to_owned(),
        ":Slow".to_owned(),
    ];
    let next = replace_custom_extensions(&current, ".MD, txt; .TXT\npdf");
    assert_eq!(
        next,
        [
            ":documents",
            ":custom",
            ":multi",
            ":slow",
            "md",
            "txt",
            "pdf"
        ]
    );
    assert!(builtin_enabled(&next, ":documents"));
    assert!(builtin_enabled(&next, ":multi"));
    assert!(builtin_enabled(&next, ":slow"));

    assert_eq!(
        replace_custom_extensions(&current, "   "),
        [":documents", ":custom", ":multi", ":slow"]
    );
    assert!(replace_custom_extensions(&[".TXT".into()], "").is_empty());
    assert!(replace_custom_extensions(&[], "").is_empty());
}

#[test]
fn file_menu_acceleration_lists_round_trip_through_behavior_toml() {
    let mut config = AremConfig::default();
    let mut custom = toggle_builtin_token(&[".TXT".into(), "md".into()], ":documents", true);
    custom = toggle_builtin_token(&custom, ":folders", true);
    custom = toggle_builtin_token(&custom, ":multi", true);
    custom = replace_custom_extensions(&custom, ".MD, txt, json");
    assert_eq!(
        custom,
        [":documents", ":folders", ":multi", "md", "txt", "json"]
    );
    assert!(
        AremConfig {
            behavior: BehaviorConfig {
                custom_first_extensions: custom.clone(),
                ..BehaviorConfig::default()
            },
            ..AremConfig::default()
        }
        .behavior
        .custom_first_multi_enabled()
    );
    config.behavior.custom_first_extensions = custom;
    config.behavior.fast_menu_extensions = parse_popup_extensions("TXT, .md, pdf");
    config.behavior.light_icon_extensions = parse_popup_extensions("png; .JPG");

    let text = config.to_toml_pretty().unwrap();
    assert!(text.contains("custom_first_extensions"));
    assert!(text.contains("fast_menu_extensions"));
    assert!(text.contains("light_icon_extensions"));
    let parsed = AremConfig::from_toml_str(&text).unwrap();
    assert_eq!(parsed, config);
    assert!(parsed.behavior.custom_first_matches(Path::new("notes.txt")));
    assert!(
        parsed
            .behavior
            .custom_first_matches(Path::new("readme.PDF"))
    );
    assert!(parsed.behavior.custom_first_matches(Path::new("data.JSON")));
    assert!(!parsed.behavior.custom_first_matches(Path::new("photo.JPG")));
    assert!(
        !parsed
            .behavior
            .custom_first_matches(Path::new("archive.zip"))
    );

    // Empty lists stay omitted so legacy config round-trips remain byte-clean.
    let defaults = AremConfig::default();
    let default_text = defaults.to_toml_pretty().unwrap();
    assert!(!default_text.contains("custom_first_extensions"));
    assert!(!default_text.contains("fast_menu_extensions"));
    assert!(!default_text.contains("light_icon_extensions"));

    let empty = BehaviorConfig {
        custom_first_extensions: toggle_builtin_token(&[":slow".into()], ":slow", false),
        ..BehaviorConfig::default()
    };
    assert!(empty.custom_first_extensions.is_empty());
    let empty_config = AremConfig {
        behavior: empty,
        ..AremConfig::default()
    };
    let empty_text = empty_config.to_toml_pretty().unwrap();
    assert!(!empty_text.contains("custom_first_extensions"));
    assert_eq!(
        AremConfig::from_toml_str(&empty_text).unwrap(),
        empty_config
    );
}

#[test]
fn nss_conversion_helper_builds_reviewable_toml_and_bilingual_summary() {
    let conversion = convert_nss_source(
        r#"
        item(title='Edit' cmd='notepad.exe' args='@sel.path')
        modify(find='Open' title='Opened')
        theme { name = 'Dark' }
        "#,
    )
    .unwrap();
    assert_eq!(conversion.items.len(), 1);
    assert_eq!(conversion.native_rules.len(), 1);
    assert_eq!(conversion.warnings.len(), 1);
    assert!(conversion.toml.contains("[[items]]"));
    assert!(conversion.toml.contains("[[native_rules]]"));
    let parsed = AremConfig::from_toml_str(&conversion.toml).unwrap();
    assert_eq!(parsed.items, conversion.items);
    assert_eq!(parsed.native_rules, conversion.native_rules);

    let report = NssReport::from_conversion(&conversion);
    let zh = nss_summary_text(UiLocale::ZhCn, &report);
    let en = nss_summary_text(UiLocale::EnUs, &report);
    assert!(zh.contains("1 个自定义菜单项"));
    assert!(zh.contains("1 条警告"));
    assert!(en.contains("1 custom items"));
    assert!(en.contains("1 warnings"));
    assert_ne!(zh, en);
    let warning = nss_warning_text(UiLocale::EnUs, &conversion.warnings[0]);
    assert!(warning.contains("unsupported_statement"));
    assert!(warning.contains("theme"));
    assert!(warning.starts_with("Line "));

    assert!(convert_nss_source("/* broken").is_err());
}
