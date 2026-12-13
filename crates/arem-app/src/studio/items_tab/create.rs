//! Editable starter rules. Files and folders are only created by a live activation.
use super::{ItemAction, MenuItemRule, RuleKind, TargetKind, Text, UiLocale, new_item};

pub(super) fn preset(locale: UiLocale) -> MenuItemRule {
    let label = |zh: &'static str, en: &'static str| if locale == UiLocale::ZhCn { zh } else { en };
    let mut group = new_item(
        RuleKind::SubMenu,
        Text::QuickCreate.get(locale),
        Some("folder"),
        None,
    );
    group.condition.targets = vec![TargetKind::Background, TargetKind::Desktop];
    let folder = |title, name: &str| {
        new_item(
            RuleKind::Item,
            title,
            Some("folder"),
            Some(ItemAction::CreateFolder { name: name.into() }),
        )
    };
    let file = |title, extension, content: &str| {
        new_item(
            RuleKind::Item,
            title,
            Some("file"),
            Some(ItemAction::CreateFile {
                name: format!("{{date}}-{{time}}.{extension}"),
                content: content.into(),
            }),
        )
    };
    group.children = vec![
        folder(label("日期文件夹", "Date folder"), "{date}"),
        folder(label("时间戳文件夹", "Timestamp folder"), "{date}-{time}"),
        folder(label("GUID 文件夹", "GUID folder"), "{guid}"),
        new_item(RuleKind::Separator, "", None, None),
        file(label("文本文档", "Text document"), "txt", ""),
        file(label("Markdown 笔记", "Markdown note"), "md", "# \n\n"),
        file("JSON", "json", "{}\n"),
        file(
            "XML",
            "xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<root />\n",
        ),
        file(
            "HTML",
            "html",
            "<!doctype html>\n<html>\n<head>\n  <meta charset=\"utf-8\">\n  <title></title>\n</head>\n<body></body>\n</html>\n",
        ),
    ];
    group
}

#[cfg(test)]
mod tests {
    use super::super::{MenuContext, PreviewContext, QuickTemplate, Settings, sample_context};
    use super::*;
    use arem_core::{AremConfig, MenuEngine, ResolvedEntry};
    #[test]
    fn editable_group_round_trips_and_only_shows_on_real_backgrounds() {
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let mut settings = Settings {
                core: AremConfig::default(),
                ..Settings::default()
            };
            settings.core.items.push(QuickTemplate::Create.rule(locale));
            settings.core.behavior.show_native_items = false;
            let text = settings.to_toml().unwrap();
            let parsed = Settings::from_toml(&text).unwrap();
            assert_eq!(parsed.core.items, settings.core.items);
            let resolve = |ctx: &MenuContext| MenuEngine::resolve(&parsed.core, ctx, None).entries;
            for kind in [
                PreviewContext::File,
                PreviewContext::Folder,
                PreviewContext::Multiple,
                PreviewContext::Taskbar,
                PreviewContext::Virtual,
            ] {
                assert!(resolve(&sample_context(kind, locale)).is_empty());
            }
            let mut ctx = sample_context(PreviewContext::Background, locale);
            for target in [TargetKind::Background, TargetKind::Desktop] {
                ctx.targets = vec![target];
                let rows = resolve(&ctx);
                let [ResolvedEntry::SubMenu(group)] = &rows[..] else {
                    panic!("{rows:?}")
                };
                assert_eq!(group.children.len(), 9);
                assert_eq!(group.title, Text::QuickCreate.get(locale));
            }
            ctx.directory = None;
            assert!(resolve(&ctx).is_empty());
        }
    }
}
