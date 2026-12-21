use super::*;
use crate::i18n::FileMenuText;

impl StudioView {
    pub(super) fn file_menu_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let locale = self.locale(cx);
        let data = self.state.read(cx);
        let custom_first = data.draft.core.behavior.custom_first_extensions.clone();
        let fast_menu_extensions = data.draft.core.behavior.fast_menu_extensions.clone();
        let light_icon_extensions = data.draft.core.behavior.light_icon_extensions.clone();
        let custom_first_input = custom_extension_input(&custom_first);
        let fast_menu_input = popup_extension_input(&fast_menu_extensions);
        let light_icon_input = popup_extension_input(&light_icon_extensions);
        let fast_menu_count = fast_menu_extensions.len();
        let light_icon_count = light_icon_extensions.len();

        // 2b. File Menu Acceleration: custom-first tokens/extensions + advanced
        // fast-menu / light-icon extension strategies.
        let palette = StudioPalette::new(cx);
        let mut builtin_chips = div().flex().flex_wrap().gap(px(6.));
        for (index, (token, label, hint)) in CUSTOM_FIRST_BUILTINS.into_iter().enumerate() {
            let selected = builtin_enabled(&custom_first, token);
            builtin_chips = builtin_chips.child(
                chip(
                    ("custom-first-token", index),
                    label.get(locale),
                    selected,
                    cx,
                )
                .tooltip(hint.get(locale))
                .accessibility_label(hint.get(locale))
                .on_click(cx.listener(move |studio, _, _, cx| {
                    let current = studio
                        .state
                        .read(cx)
                        .draft
                        .core
                        .behavior
                        .custom_first_extensions
                        .clone();
                    let enabled = !builtin_enabled(&current, token);
                    let next = toggle_builtin_token(&current, token, enabled);
                    studio.edit(cx, |settings| {
                        settings.core.behavior.custom_first_extensions = next;
                    });
                })),
            );
        }
        let custom_extensions_field = self.form_input(
            FieldSpec::new(
                "custom-first-extensions",
                FileMenuText::CustomExtensionsLabel.get(locale),
                custom_first_input,
            )
            .placeholder("txt, md, json"),
            window,
            cx,
            |studio, value, cx| {
                studio.edit(cx, |settings| {
                    let next = replace_custom_extensions(
                        &settings.core.behavior.custom_first_extensions,
                        &value,
                    );
                    settings.core.behavior.custom_first_extensions = next;
                });
            },
        );
        let custom_first_block = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(palette.text)
                            .child(FileMenuText::CustomFirstTitle.get(locale)),
                    )
                    .child(status_badge(
                        if custom_first.is_empty() {
                            FileMenuText::CustomFirstOff.get(locale)
                        } else {
                            FileMenuText::CustomFirstOn.get(locale)
                        },
                        if custom_first.is_empty() {
                            StatusTone::Muted
                        } else {
                            StatusTone::Success
                        },
                        cx,
                    )),
            )
            .child(note(FileMenuText::CustomFirstHint.get(locale), cx))
            .child(builtin_chips)
            .child(custom_extensions_field)
            .child(note(FileMenuText::CustomExtensionsNote.get(locale), cx));
        let file_menu_group = setting_group(
            FileMenuText::SectionTitle.get(locale),
            Some(FileMenuText::SectionDescription.get(locale).into()),
            vec![setting_block(custom_first_block).into_any_element()],
            cx,
        );

        let advanced_open = self.system.show_file_menu_advanced;
        let advanced_body = if advanced_open {
            let fast_menu_field = self.form_input(
                FieldSpec::new(
                    "fast-menu-extensions",
                    FileMenuText::FastMenuLabel.get(locale),
                    fast_menu_input,
                )
                .placeholder("txt, md, pdf"),
                window,
                cx,
                |studio, value, cx| {
                    studio.edit(cx, |settings| {
                        settings.core.behavior.fast_menu_extensions =
                            parse_popup_extensions(&value);
                    });
                },
            );
            let light_icon_field = self.form_input(
                FieldSpec::new(
                    "light-icon-extensions",
                    FileMenuText::LightIconLabel.get(locale),
                    light_icon_input,
                )
                .placeholder("png, jpg, webp"),
                window,
                cx,
                |studio, value, cx| {
                    studio.edit(cx, |settings| {
                        settings.core.behavior.light_icon_extensions =
                            parse_popup_extensions(&value);
                    });
                },
            );
            Some(
                setting_block(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(note(FileMenuText::AdvancedRequirement.get(locale), cx))
                        .child(note(FileMenuText::ExtensionInputHint.get(locale), cx))
                        .child(fast_menu_field)
                        .child(note(FileMenuText::FastMenuNote.get(locale), cx))
                        .child(light_icon_field)
                        .child(note(FileMenuText::LightIconNote.get(locale), cx)),
                )
                .into_any_element(),
            )
        } else {
            None
        };
        let file_menu_advanced = disclosure_group(
            "toggle-file-menu-advanced",
            FileMenuText::AdvancedTitle.get(locale),
            Some(FileMenuText::AdvancedDescription.get(locale).into()),
            Some(format!("{}", fast_menu_count + light_icon_count).into()),
            |studio, _, _, cx| {
                studio.system.show_file_menu_advanced = !studio.system.show_file_menu_advanced;
                cx.notify();
            },
            advanced_body,
            cx,
        );
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_4()
            .child(file_menu_group)
            .child(file_menu_advanced)
    }
}

pub(super) const CUSTOM_FIRST_BUILTINS: [(&str, FileMenuText, FileMenuText); 6] = [
    (
        ":documents",
        FileMenuText::BuiltinDocuments,
        FileMenuText::BuiltinDocumentsHint,
    ),
    (
        ":images",
        FileMenuText::BuiltinImages,
        FileMenuText::BuiltinImagesHint,
    ),
    (
        ":archives",
        FileMenuText::BuiltinArchives,
        FileMenuText::BuiltinArchivesHint,
    ),
    (
        ":folders",
        FileMenuText::BuiltinFolders,
        FileMenuText::BuiltinFoldersHint,
    ),
    (
        ":multi",
        FileMenuText::BuiltinMulti,
        FileMenuText::BuiltinMultiHint,
    ),
    (
        ":slow",
        FileMenuText::BuiltinSlow,
        FileMenuText::BuiltinSlowHint,
    ),
];

fn canonical_builtin_token(token: &str) -> Option<&'static str> {
    let trimmed = token.trim();
    CUSTOM_FIRST_BUILTINS
        .iter()
        .map(|(candidate, _, _)| *candidate)
        .find(|candidate| trimmed.eq_ignore_ascii_case(candidate))
}

pub(super) fn builtin_enabled(entries: &[String], token: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry.trim().eq_ignore_ascii_case(token.trim()))
}

fn preserve_custom_first_tokens(entries: &[String]) -> Vec<String> {
    let mut tokens = Vec::new();
    for entry in entries {
        let trimmed = entry.trim();
        if !trimmed.starts_with(':') {
            continue;
        }
        let canonical = canonical_builtin_token(trimmed).unwrap_or(trimmed);
        if !tokens
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(canonical))
        {
            tokens.push(canonical.to_owned());
        }
    }
    tokens
}

pub(super) fn toggle_builtin_token(entries: &[String], token: &str, enabled: bool) -> Vec<String> {
    let canonical = canonical_builtin_token(token).unwrap_or(token.trim());
    let mut next = preserve_custom_first_tokens(entries);
    next.retain(|existing| !existing.eq_ignore_ascii_case(canonical));
    if enabled {
        next.push(canonical.to_owned());
    }
    let mut extensions: Vec<String> = Vec::new();
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            continue;
        }
        if !extensions
            .iter()
            .any(|existing: &String| existing.to_lowercase() == trimmed.to_lowercase())
        {
            extensions.push(trimmed.to_owned());
        }
    }
    next.extend(extensions);
    next
}

fn normalize_extension(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with(':') {
        return None;
    }
    let without_dot = trimmed.trim_start_matches('.');
    if without_dot.is_empty() || without_dot.contains(['*', '?', '/', '\\', '.', ':']) {
        return None;
    }
    Some(without_dot.to_lowercase())
}

pub(super) fn parse_extension_tokens(input: &str) -> Vec<String> {
    let mut extensions = Vec::new();
    for raw in input.split(|character: char| {
        character.is_whitespace() || matches!(character, ',' | ';' | '，' | '；')
    }) {
        let Some(extension) = normalize_extension(raw) else {
            continue;
        };
        if !extensions.contains(&extension) {
            extensions.push(extension);
        }
    }
    extensions
}

pub(super) fn parse_popup_extensions(input: &str) -> Vec<String> {
    let mut extensions = Vec::new();
    for extension in parse_extension_tokens(input) {
        if extension.len() > 16
            || !extension
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            continue;
        }
        extensions.push(extension);
        if extensions.len() == 32 {
            break;
        }
    }
    extensions
}

pub(super) fn custom_extension_input(entries: &[String]) -> String {
    parse_extension_tokens(&entries.join(", ")).join(", ")
}

pub(super) fn popup_extension_input(entries: &[String]) -> String {
    parse_popup_extensions(&entries.join(", ")).join(", ")
}

pub(super) fn replace_custom_extensions(entries: &[String], input: &str) -> Vec<String> {
    let mut next = preserve_custom_first_tokens(entries);
    next.extend(parse_extension_tokens(input));
    next
}
