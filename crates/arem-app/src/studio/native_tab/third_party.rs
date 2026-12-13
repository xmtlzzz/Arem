use super::{MatchCondition, NativeItemRule, NativeOperation, Settings, UiLocale};

struct Group {
    id: &'static str,
    zh: &'static str,
    en: &'static str,
    icon: &'static str,
    patterns: &'static [&'static str],
}

// Match both languages regardless of Studio locale. Keep wildcards inside
// filename slots so unrelated commands (including Explorer's ZIP action) stay put.
const GROUPS: &[Group] = &[
    Group {
        id: "third-party-archives",
        zh: "压缩工具",
        en: "Archive tools",
        icon: "archive",
        patterns: &[
            "Bandizip",
            "7-Zip",
            "WinRAR",
            "PeaZip",
            "NanaZip",
            "360压缩",
            "好压",
            "使用 Bandizip 打开",
            "Open with Bandizip",
            "Open with WinRAR",
            "用 WinRAR 打开",
            "使用 WinRAR 打开",
            "Extract Here",
            "解压到当前文件夹",
            "解压到当前目录",
            "新建压缩包 (Bandizip)",
            "新建压缩包（Bandizip）",
            "Create archive (Bandizip)",
            "New archive (Bandizip)",
            "添加到压缩文件",
            "添加到压缩包",
            "Add to archive",
            "压缩为“*.zip”",
            "压缩为“*.7z”",
            "压缩为\"*.zip\"",
            "压缩为\"*.7z\"",
            "Compress to \"*.zip\"",
            "Compress to \"*.7z\"",
            "Compress to \"*.rar\"",
            "添加到“*.rar”",
            "添加到“*.zip”",
            "添加到“*.7z”",
            "添加到\"*.rar\"",
            "添加到\"*.zip\"",
            "添加到\"*.7z\"",
            "添加到 \"*.rar\"",
            "添加到 \"*.zip\"",
            "添加到 \"*.7z\"",
            "Add to \"*.rar\"",
            "Add to \"*.zip\"",
            "Add to \"*.7z\"",
            "Add to '*.7z'",
            "Add to '*.zip'",
        ],
    },
    Group {
        id: "third-party-editors",
        zh: "编辑器",
        en: "Editors",
        icon: "edit",
        patterns: &[
            "通过 Code 打开",
            "使用 Code 打开",
            "Open with Code",
            "通过 Cursor 打开",
            "Open with Cursor",
            "以 Notepad++ 编辑",
            "使用 Notepad++ 编辑",
            "Edit with Notepad++",
            "Open with Sublime Text",
            "使用 Sublime Text 打开",
            "通过 Visual Studio Code 打开",
            "Open with Visual Studio Code",
            "Open with Code - Insiders",
            "通过 Code - Insiders 打开",
            "使用 Cursor 打开",
            "用 Notepad++ 编辑",
            "使用 Notepad++ 打開",
            "用 Sublime Text 打开",
            "Open with WebStorm",
            "Open Folder as IntelliJ IDEA Project",
        ],
    },
    Group {
        id: "third-party-transfers",
        zh: "传输与云盘",
        en: "Transfers and cloud",
        icon: "globe",
        patterns: &[
            "Send with Tailscale",
            "使用 ToDesk 快传文件",
            "使用微信输入法隔空传送",
            "上传到百度网盘",
            "上传到百度网盘同步空间",
            "移动到 OneDrive",
            "Move to OneDrive",
            "移至 Dropbox",
            "Move to Dropbox",
            "Share with Dropbox",
            "Move to Google Drive",
            "移至 Google 云端硬盘",
            "上传到夸克网盘",
            "上传到阿里云盘",
            "上传到腾讯微云",
            "Share with OneDrive",
            "通过 OneDrive 共享",
        ],
    },
    Group {
        id: "third-party-security",
        zh: "安全工具",
        en: "Security tools",
        icon: "shield",
        patterns: &[
            "使用火绒安全进行杀毒",
            "使用火绒安全进行解除占用",
            "使用火绒安全进行粉碎文件",
            "使用火绒安全解除占用",
            "使用火绒安全解锁占用",
            "使用火绒安全粉碎文件",
            "使用 360 杀毒扫描",
            "Scan with Malwarebytes",
            "Scan with ESET Internet Security",
            "Scan with ESET Endpoint Antivirus",
            "Scan with Avast",
            "使用 360 安全卫士扫描",
            "使用 360 强力删除",
        ],
    },
    Group {
        id: "third-party-developer",
        zh: "开发工具",
        en: "Developer tools",
        icon: "code",
        patterns: &[
            "Git Bash Here",
            "Git GUI Here",
            "Open Git Bash here",
            "Open Git GUI here",
            "在此处打开 Git Bash",
            "在此处打开 Git GUI",
            "TortoiseGit",
            "TortoiseSVN",
            "Git Extensions",
            "Open Git Extensions",
            "Open in GitHub Desktop",
            "在 GitHub Desktop 中打开",
            "Open with GitKraken",
            "Open in Visual Studio",
            "在 Visual Studio 中打开",
        ],
    },
];

pub(super) fn apply(settings: &mut Settings) -> Option<usize> {
    // Last matching placement wins. Prepend only missing rules, retaining
    // explicit placements, disabled presets, edits and imported rule IDs.
    let zh = settings.core.behavior.locale == UiLocale::ZhCn;
    let mut insert_at = 0;
    for group in GROUPS {
        if settings.rule_source(group.id).is_some()
            || settings.core.native_rules.iter().any(|r| r.id == group.id)
        {
            continue;
        }
        settings.core.native_rules.insert(
            insert_at,
            NativeItemRule {
                id: group.id.into(),
                enabled: true,
                title: None,
                verb: None,
                find: group.patterns.iter().map(|&s| s.to_owned()).collect(),
                parent_path: Some(Vec::new()),
                condition: MatchCondition::default(),
                operation: NativeOperation::MoveToSubmenu {
                    submenu_title: if zh { group.zh } else { group.en }.into(),
                    submenu_icon: Some(group.icon.into()),
                },
            },
        );
        insert_at += 1;
    }
    settings
        .core
        .native_rules
        .iter()
        .position(|r| GROUPS.iter().any(|g| r.id == g.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use arem_core::{
        AremConfig, MenuContext, MenuEngine, NativeMenuItem, ResolvedEntry, ResolvedOrigin,
        menu::matching_native_rules,
    };

    fn menu(labels: &[&str]) -> MenuContext {
        MenuContext {
            native_items: labels
                .iter()
                .enumerate()
                .map(|(i, label)| NativeMenuItem {
                    command_id: i as u32 + 1,
                    raw_title: (*label).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn settings(locale: UiLocale) -> Settings {
        let mut settings = Settings {
            core: AremConfig::default(),
            ..Settings::default()
        };
        settings.core.behavior.locale = locale;
        settings
    }

    #[test]
    fn extension_aliases_remain_exact_and_fit_the_pattern_budget() {
        let mut settings = settings(UiLocale::ZhCn);
        apply(&mut settings);
        let ctx = menu(&[
            "NanaZip",
            "用 Notepad++ 编辑",
            "上传到夸克网盘",
            "Scan with Avast...",
            "Open in GitHub Desktop",
            "Uninstall NanaZip",
            "Open in Visual Studio Helper",
        ]);
        for (i, group) in GROUPS.iter().enumerate() {
            let rule = &settings.core.native_rules[i];
            assert!(arem_core::validate_native_find(&rule.find).is_ok());
            assert_eq!(matching_native_rules(&settings.core, &ctx, &[i]), [rule]);
            assert_eq!(rule.id, group.id);
        }
        for i in GROUPS.len()..ctx.native_items.len() {
            assert!(matching_native_rules(&settings.core, &ctx, &[i]).is_empty());
        }
    }

    #[test]
    fn root_groups_keep_original_commands_across_languages() {
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let mut settings = settings(locale);
            let ctx = menu(&[
                "压缩为“密码.zip”",
                "压缩为“密码.7z”",
                "新建压缩包 (Bandizip)...",
                "Add to \"My File.RAR\"",
                "添加到 \"测试.7z\"",
                "通过 Code 打开",
                "以 &Notepad++ 编辑",
                "Send with Tailscale...",
                "使用 ToDesk 快传文件",
                "使用微信输入法隔空传送",
                "上传到百度网盘",
                "使用火绒安全进行杀毒",
                "使用火绒安全解除占用",
                "使用火绒安全解锁占用",
                "使用火绒安全粉碎文件",
                "Git Bash Here",
                "Git GUI Here",
            ]);
            assert!(settings.core.native_rules.is_empty());
            assert_eq!(apply(&mut settings), Some(0));
            let resolved = MenuEngine::resolve(&settings.core, &ctx, None);
            assert_eq!(resolved.entries.len(), GROUPS.len());
            let mut id = 1;
            for ((entry, group), count) in resolved.entries.iter().zip(GROUPS).zip([5, 2, 4, 4, 2])
            {
                let ResolvedEntry::SubMenu(submenu) = entry else {
                    panic!("{entry:?}")
                };
                assert_eq!(
                    submenu.title,
                    if locale == UiLocale::ZhCn {
                        group.zh
                    } else {
                        group.en
                    }
                );
                assert_eq!(submenu.children.len(), count);
                for child in &submenu.children {
                    let ResolvedEntry::Action(action) = child else {
                        panic!("{child:?}")
                    };
                    assert_eq!(
                        action.origin,
                        ResolvedOrigin::Native {
                            command_id: id,
                            verb: None
                        }
                    );
                    assert_eq!(
                        action.title,
                        ctx.native_items[id as usize - 1].display_title()
                    );
                    id += 1;
                }
            }
        }
    }

    #[test]
    fn ignores_unrelated_labels_and_nested_commands() {
        let mut settings = settings(UiLocale::ZhCn);
        apply(&mut settings);
        let mut ctx = menu(&[
            "压缩为 ZIP 文件",
            "Compress to ZIP file",
            "Open with",
            "用手机打开",
            "同步至其它设备",
            "Open with Code Helper",
            "Uninstall WinRAR",
            "压缩为“密码.zip”后上传",
            "Other",
        ]);
        ctx.native_items.last_mut().unwrap().children =
            menu(&["7-Zip", "Git Bash Here"]).native_items;
        for i in 0..ctx.native_items.len() {
            assert!(matching_native_rules(&settings.core, &ctx, &[i]).is_empty());
        }
        for i in 0..2 {
            assert!(
                matching_native_rules(&settings.core, &ctx, &[ctx.native_items.len() - 1, i])
                    .is_empty()
            );
        }
    }

    #[test]
    fn existing_placements_win_and_reapplying_preserves_edits() {
        let mut settings = settings(UiLocale::EnUs);
        let ctx = menu(&["7-Zip", "Git Bash Here"]);
        let manual =
            super::super::new_rule(Some("Git Bash Here".into()), NativeOperation::PromoteToTop);
        settings.core.native_rules.push(manual.clone());
        apply(&mut settings);
        assert_eq!(settings.core.native_rules.last(), Some(&manual));
        let resolved = MenuEngine::resolve(&settings.core, &ctx, None);
        assert!(
            matches!(&resolved.entries[0], ResolvedEntry::Action(a) if a.title == "Git Bash Here")
        );
        assert!(matches!(
            resolved.entries.as_slice(),
            [ResolvedEntry::Action(_), ResolvedEntry::Separator, ResolvedEntry::SubMenu(s)]
                if s.title == "Archive tools" && s.children.len() == 1
        ));
        settings.core.native_rules[0].find.push("!*private*".into());
        settings.core.native_rules[1].enabled = false;
        let before = settings.clone();
        apply(&mut settings);
        assert_eq!(settings, before);
    }
}
