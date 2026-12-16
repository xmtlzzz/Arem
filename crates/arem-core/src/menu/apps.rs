//! Arem-only visibility. IDs describe captions, never COM objects, code or paths.
use super::*;
use crate::context::native_title_key;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Scope {
    #[default]
    Files,
    Background,
    New,
}

impl Scope {
    pub fn root(ctx: &MenuContext) -> Option<Self> {
        if ctx.is_virtual() || ctx.targets.contains(&TargetKind::Taskbar) {
            None
        } else if ctx
            .targets
            .iter()
            .any(|v| matches!(v, TargetKind::Desktop | TargetKind::Background))
        {
            Some(Self::Background)
        } else if ctx.targets.iter().any(|v| {
            matches!(
                v,
                TargetKind::File | TargetKind::Directory | TargetKind::Drive
            )
        }) {
            Some(Self::Files)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HiddenMenus {
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub files: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub background: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub new: BTreeSet<String>,
}

impl HiddenMenus {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.background.is_empty() && self.new.is_empty()
    }
    pub fn entries(&self, scope: Scope) -> &BTreeSet<String> {
        match scope {
            Scope::Files => &self.files,
            Scope::Background => &self.background,
            Scope::New => &self.new,
        }
    }
    pub fn entries_mut(&mut self, scope: Scope) -> &mut BTreeSet<String> {
        match scope {
            Scope::Files => &mut self.files,
            Scope::Background => &mut self.background,
            Scope::New => &mut self.new,
        }
    }
}

// Match complete original labels only. Unbranded archive verbs must not be
// attributed to a specific vendor just because it happens to be installed.
pub fn key(scope: Scope, title: &str) -> String {
    let label = native_title_key(title);
    if scope != Scope::New {
        let app = match label.as_str() {
            "以 notepad++ 编辑"
            | "使用 notepad++ 编辑"
            | "用 notepad++ 编辑"
            | "使用 notepad++ 打開"
            | "edit with notepad++" => "Notepad++",
            "通过 code 打开"
            | "使用 code 打开"
            | "open with code"
            | "通过 visual studio code 打开"
            | "open with visual studio code" => "VS Code",
            "git bash here"
            | "git gui here"
            | "open git bash here"
            | "open git gui here"
            | "在此处打开 git bash"
            | "在此处打开 git gui" => "Git",
            "7-zip" => "7-Zip",
            "bandizip"
            | "使用 bandizip 打开"
            | "open with bandizip"
            | "新建压缩包 (bandizip)"
            | "新建压缩包（bandizip）"
            | "create archive (bandizip)"
            | "new archive (bandizip)" => "Bandizip",
            "winrar" | "open with winrar" | "用 winrar 打开" | "使用 winrar 打开" => {
                "WinRAR"
            }
            "send with tailscale" => "Tailscale",
            "使用 todesk 快传文件" => "ToDesk",
            "使用微信输入法隔空传送" => "微信输入法",
            "上传到百度网盘" | "上传到百度网盘同步空间" => "百度网盘",
            "移动到 onedrive"
            | "move to onedrive"
            | "share with onedrive"
            | "通过 onedrive 共享" => "OneDrive",
            "上传到夸克网盘" => "夸克网盘",
            "使用火绒安全进行杀毒"
            | "使用火绒安全进行解除占用"
            | "使用火绒安全进行粉碎文件"
            | "使用火绒安全解除占用"
            | "使用火绒安全解锁占用"
            | "使用火绒安全粉碎文件" => "火绒安全",
            _ => "",
        };
        if !app.is_empty() {
            return format!("app:{app}");
        }
        // Treat variable filenames as slots, without saving the selected path.
        for (prefix, end) in [
            ("压缩为“", "”"),
            ("压缩为\"", "\""),
            ("compress to \"", "\""),
            ("添加到“", "”"),
            ("添加到\"", "\""),
            ("add to \"", "\""),
        ] {
            if let Some(name) = label.strip_prefix(prefix).and_then(|v| v.strip_suffix(end))
                && let Some((stem, ext)) = name.rsplit_once('.')
                && !stem.is_empty()
                && matches!(ext, "7z" | "zip" | "rar")
            {
                return format!("archive:{prefix}*.{ext}{end}");
            }
        }
    }
    format!("title:{label}")
}

pub fn is_new(parent: &NativeMenuItem) -> bool {
    parent
        .effective_verb()
        .is_some_and(|verb| verb.eq_ignore_ascii_case("new"))
}

#[derive(Clone, Copy)]
pub(super) struct Filter<'a> {
    hidden: &'a HiddenMenus,
    root: Scope,
}
impl<'a> Filter<'a> {
    pub fn new(hidden: &'a HiddenMenus, ctx: &MenuContext) -> Option<Self> {
        if hidden.is_empty() {
            return None;
        }
        Some(Self {
            hidden,
            root: Scope::root(ctx)?,
        })
    }
    pub fn level(self, parents: &[&NativeMenuItem]) -> Option<(Scope, &'a BTreeSet<String>)> {
        let scope = match parents {
            [] => self.root,
            [parent]
                if self.root == Scope::Background
                    && !self.hidden.new.is_empty()
                    && is_new(parent) =>
            {
                Scope::New
            }
            _ => return None,
        };
        let set = self.hidden.entries(scope);
        (!set.is_empty()).then_some((scope, set))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn leaf(command_id: u32, title: &str) -> NativeMenuItem {
        NativeMenuItem {
            command_id,
            title: title.into(),
            ..Default::default()
        }
    }
    fn menu(config: &AremConfig, ctx: &MenuContext) -> Vec<ResolvedEntry> {
        MenuEngine::resolve(config, ctx, None).entries
    }
    #[test]
    fn file_switch_hides_group_before_renaming_without_reindexing_submenus() {
        let mut config = AremConfig::default();
        let mut ctx = MenuContext {
            targets: vec![TargetKind::File, TargetKind::Multiple],
            native_items: vec![
                leaf(1, "Git Bash Here"),
                leaf(2, "在此处打开 Git GUI"),
                NativeMenuItem {
                    deferred: true,
                    ..leaf(0, "Other")
                },
            ],
            ..Default::default()
        };
        config.behavior.hidden_menus.files.insert("app:Git".into());
        config.native_rules.push(NativeItemRule {
            id: "rename".into(),
            enabled: true,
            title: Some("Git Bash Here".into()),
            parent_path: None,
            find: Vec::new(),
            verb: None,
            condition: Default::default(),
            operation: NativeOperation::Rename {
                new_title: "Shell".into(),
                new_icon: None,
            },
        });
        assert!(
            matches!(&menu(&config,&ctx)[..],[ResolvedEntry::SubMenu(row)] if row.deferred_index==Some(2))
        );
        ctx.targets = vec![TargetKind::Desktop];
        assert_eq!(menu(&config, &ctx).len(), 3);
        ctx.targets = vec![TargetKind::Directory];
        config.enabled = false;
        assert_eq!(menu(&config, &ctx).len(), 3);
        config.enabled = true;
        assert!(matching_native_rules(&config, &ctx, &[0]).is_empty());
        config.behavior.hidden_menus.files.clear();
        assert_eq!(matching_native_rules(&config, &ctx, &[0]).len(), 1);
        assert_eq!(menu(&config, &ctx).len(), 3);
    }
    #[test]
    fn new_scope_only_hides_direct_children_of_original_new() {
        let mut config = AremConfig::default();
        config
            .behavior
            .hidden_menus
            .new
            .insert(key(Scope::New, "Text Document"));
        let ctx = MenuContext {
            targets: vec![TargetKind::Background],
            native_items: vec![
                leaf(1, "Text Document"),
                NativeMenuItem {
                    children: vec![leaf(2, "Text Document"), leaf(3, "Folder")],
                    ..leaf(0, "新建(W)")
                },
                NativeMenuItem {
                    children: vec![leaf(4, "Text Document")],
                    ..leaf(0, "Tools")
                },
            ],
            ..Default::default()
        };
        let rows = menu(&config, &ctx);
        assert_eq!(rows.len(), 3);
        assert!(
            matches!(&rows[1],ResolvedEntry::SubMenu(row) if matches!(&row.children[..],[ResolvedEntry::Action(a)] if a.title=="Folder"))
        );
        assert!(matches!(&rows[2],ResolvedEntry::SubMenu(row) if row.children.len()==1));
    }
    #[test]
    fn archive_filenames_and_mnemonics_do_not_leak_into_keys() {
        assert_eq!(
            key(Scope::Files, "压缩为“机密.zip”(X)"),
            "archive:压缩为“*.zip”"
        );
        assert_ne!(
            key(Scope::Files, "压缩为“机密.zip”"),
            key(Scope::Files, "压缩为“机密.7z”")
        );
        assert_eq!(
            key(Scope::Files, "Edit with Notepad++..."),
            key(Scope::Files, "以 Notepad++ 编辑")
        );
        assert_ne!(
            key(Scope::Files, "Send with Tailscale Pro"),
            key(Scope::Files, "Send with Tailscale")
        );
    }
}
