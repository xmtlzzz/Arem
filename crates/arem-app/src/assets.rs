//! Keep GPUI's component icons plus the subset used by Arem itself.
use gpui_kit::{AssetSource, Result, SharedString, assets::Assets};
use std::borrow::Cow;

gpui_kit::assets::icon_assets!(
    MenuIcons,
    [
        AppWindow,
        Archive,
        ArchiveRestore,
        ArrowDown,
        ArrowUp,
        Check,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        ChevronUp,
        Clipboard,
        Cloud,
        Code,
        Columns2,
        Copy,
        Download,
        Eject,
        Ellipsis,
        ExternalLink,
        Eye,
        File,
        FileText,
        Folder,
        FolderOpen,
        FolderPlus,
        GitBranch,
        Globe,
        Group,
        HardDrive,
        Info,
        Layers,
        Link,
        ListTree,
        Minimize,
        Minus,
        Monitor,
        Network,
        Palette,
        Pencil,
        Pin,
        PinOff,
        Play,
        Plug,
        Plus,
        Power,
        Printer,
        Redo,
        RefreshCw,
        RotateCcw,
        RotateCw,
        Rows2,
        Save,
        Scissors,
        Search,
        Settings,
        Shield,
        SortAscending,
        Star,
        StarOff,
        Terminal,
        Trash,
        Undo,
        User,
        Users,
        Wrench
    ]
);

pub struct AppAssets;
impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match MenuIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(MenuIcons.list(path)?);
        paths.sort_unstable();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_commands_and_component_assets_are_bundled() {
        for command in arem_core::context::NATIVE_COMMANDS {
            let path = crate::theme::semantic_icon(Some(command.verb)).path();
            assert!(AppAssets.load(&path).unwrap().is_some(), "{path}");
        }
        for key in arem_core::BUILTIN_ICON_KEYS {
            let path = crate::theme::semantic_icon(Some(key)).path();
            assert!(
                AppAssets.load(&path).unwrap().is_some(),
                "missing bundled asset for BUILTIN_ICON_KEYS entry `{key}` ({path})"
            );
        }
        let icons = AppAssets.list("icons/").unwrap();
        assert!(icons.len() >= Assets.list("icons/").unwrap().len());
        assert!(icons.len() < gpui_kit::assets::AllAssets.list("icons/").unwrap().len());
    }
}
