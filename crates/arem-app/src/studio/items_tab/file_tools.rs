use super::{BuiltinCommand, ItemAction, MenuItemRule, RuleKind, Text, UiLocale, new_item};
use crate::i18n::builtin_label;

pub(super) fn preset(locale: UiLocale) -> MenuItemRule {
    let mut group = new_item(
        RuleKind::SubMenu,
        Text::FileTools.get(locale),
        Some("folder"),
        None,
    );
    let files = "sel.count > 0 && sel.count <= 512 && sel.is_file && !sel.is_dir && !sel.is_drive";
    for (command, condition) in [
        (BuiltinCommand::ChangeExtension, files),
        (BuiltinCommand::AddFilePrefix, files),
        (BuiltinCommand::InvertSelection, "sel.has_view"),
    ] {
        let mut item = new_item(
            RuleKind::Item,
            builtin_label(command).get(locale),
            Some("file"),
            Some(ItemAction::Builtin { command }),
        );
        item.condition.where_expr = Some(condition.into());
        group.children.push(item);
    }
    group
}

#[cfg(test)]
mod tests {
    use super::super::{MenuContext, QuickTemplate, Settings};
    use super::*;
    use arem_core::{AremConfig, MenuEngine};

    #[test]
    fn file_tools_round_trip_and_require_the_right_context() {
        for locale in [UiLocale::ZhCn, UiLocale::EnUs] {
            let mut settings = Settings {
                core: AremConfig::default(),
                ..Settings::default()
            };
            settings
                .core
                .items
                .push(QuickTemplate::FileTools.rule(locale));
            settings.core.behavior.show_native_items = false;
            let parsed = Settings::from_toml(&settings.to_toml().unwrap()).unwrap();
            assert_eq!(parsed.core.items, settings.core.items);
            let resolve =
                |ctx: &MenuContext| MenuEngine::resolve(&parsed.core, ctx, None).filter_flat("");
            assert!(resolve(&MenuContext::sample_folder()).is_empty());
            let mut ctx = MenuContext::sample_multi_select();
            assert_eq!(resolve(&ctx).len(), 2);
            ctx.capture = Some(Box::default());
            ctx.capture.as_mut().unwrap().explorer_view = 123;
            assert_eq!(resolve(&ctx).len(), 3);
            let mut background = MenuContext::sample_background();
            background.capture = ctx.capture;
            assert_eq!(
                resolve(&background)[0].title,
                Text::InvertSelection.get(locale)
            );
        }
    }
}
