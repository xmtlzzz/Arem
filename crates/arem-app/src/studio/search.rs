use arem_core::UiLocale;
use gpui_kit::assets::IconName;

use super::Tab;
use crate::i18n::{FileMenuText, Text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SearchTarget {
    ItemsStructure,
    ItemsScene,
    ItemsTemplates,
    ItemsAdvanced,
    NativeQuickActions,
    NativeRules,
    Applications,
    InspectorCapture,
    ThemePresets,
    ThemeMaterial,
    ThemeIcons,
    ThemeColors,
    ThemeBehavior,
    SystemIntegration,
    SystemRenderer,
    SystemFileMenu,
    SystemTaskbar,
    SystemBypass,
    SystemDiagnostics,
    SystemConfig,
    SystemHistory,
    SystemUpdates,
    SystemModules,
    SystemImportToml,
}

impl SearchTarget {
    pub(super) fn tab(self) -> Tab {
        match self {
            Self::ItemsScene | Self::ItemsStructure => Tab::Items,
            Self::ItemsTemplates | Self::ItemsAdvanced => Tab::Items,
            Self::NativeQuickActions | Self::NativeRules => Tab::Organize,
            Self::Applications => Tab::Organize,
            Self::InspectorCapture => Tab::Organize,
            Self::ThemePresets
            | Self::ThemeMaterial
            | Self::ThemeIcons
            | Self::ThemeColors
            | Self::ThemeBehavior => Tab::Theme,
            Self::SystemIntegration
            | Self::SystemRenderer
            | Self::SystemFileMenu
            | Self::SystemTaskbar
            | Self::SystemBypass
            | Self::SystemDiagnostics
            | Self::SystemHistory
            | Self::SystemConfig
            | Self::SystemUpdates
            | Self::SystemModules
            | Self::SystemImportToml => Tab::System,
        }
    }
}

pub(super) struct SearchEntry {
    pub id: &'static str,
    pub target: SearchTarget,
    pub title: SearchTitle,
    pub tab_label: Text,
    pub icon: IconName,
    pub keywords_zh: &'static str,
    pub keywords_en: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum SearchTitle {
    Runtime(Text),
    FileMenu(FileMenuText),
}

impl SearchTitle {
    pub(super) fn get(self, locale: UiLocale) -> &'static str {
        match self {
            Self::Runtime(text) => text.get(locale),
            Self::FileMenu(text) => text.get(locale),
        }
    }
}

const ENTRIES: &[SearchEntry] = &[
    SearchEntry {
        id: "search-applications",
        target: SearchTarget::Applications,
        title: SearchTitle::Runtime(Text::ApplicationsTab),
        tab_label: Text::ApplicationsTab,
        icon: IconName::AppWindow,
        keywords_zh: "隐藏 恢复 第三方 软件 桌面 新建 菜单 开关 右键管理",
        keywords_en: "hide restore apps desktop new shell extensions toggle menu",
    },
    SearchEntry {
        id: "search-scene",
        target: SearchTarget::ItemsScene,
        title: SearchTitle::Runtime(Text::MenuScene),
        tab_label: Text::ItemsTab,
        icon: IconName::Layers,
        keywords_zh: "场景 自动 开发 日常 极简 更多命令",
        keywords_en: "profile automatic development daily minimal more commands",
    },
    SearchEntry {
        id: "search-items-templates",
        target: SearchTarget::ItemsTemplates,
        title: SearchTitle::Runtime(Text::QuickTemplates),
        tab_label: Text::ItemsTab,
        icon: IconName::Plus,
        keywords_zh: "模板 终端 脚本 文件管理 批量复制 常用位置 动态目录 新建",
        keywords_en: "template terminal script file tools copy places folder create",
    },
    SearchEntry {
        id: "search-items-structure",
        target: SearchTarget::ItemsStructure,
        title: SearchTitle::Runtime(Text::MenuStructure),
        tab_label: Text::ItemsTab,
        icon: IconName::ListTree,
        keywords_zh: "自定义菜单 菜单项 子菜单 分隔线 图标 动作 命令",
        keywords_en: "custom menu items submenu separator icon action launch shell",
    },
    SearchEntry {
        id: "search-items-advanced",
        target: SearchTarget::ItemsAdvanced,
        title: SearchTitle::Runtime(Text::AdvancedSettings),
        tab_label: Text::ItemsTab,
        icon: IconName::Settings,
        keywords_zh: "高级条件 位置 副标题 扩展名 表达式 工作目录 隐藏窗口 逐个执行 shift",
        keywords_en: "advanced position subtitle extensions where expression working directory hidden for each shift",
    },
    SearchEntry {
        id: "search-native-quick",
        target: SearchTarget::NativeQuickActions,
        title: SearchTitle::Runtime(Text::QuickActions),
        tab_label: Text::NativeTab,
        icon: IconName::Scissors,
        keywords_zh: "快捷操作栏 剪切 复制 粘贴 重命名 删除 属性 精简菜单",
        keywords_en: "quick actions bar cut copy paste rename delete properties compact",
    },
    SearchEntry {
        id: "search-native-rules",
        target: SearchTarget::NativeRules,
        title: SearchTitle::Runtime(Text::NativeMenus),
        tab_label: Text::NativeTab,
        icon: IconName::Layers,
        keywords_zh: "原生菜单 第三方 隐藏 重命名 收纳 置顶 置底 通配符 find verb 智能规则检查 冲突",
        keywords_en: "native third party hide rename group submenu pin top bottom wildcard find verb check rules conflict",
    },
    SearchEntry {
        id: "search-inspector",
        target: SearchTarget::InspectorCapture,
        title: SearchTitle::Runtime(Text::InspectorTab),
        tab_label: Text::InspectorTab,
        icon: IconName::Search,
        keywords_zh: "检查器 抓包 读取右键 快照 拖拽 排序 原始菜单",
        keywords_en: "inspector capture snapshot drag reorder original explorer menu",
    },
    SearchEntry {
        id: "search-theme-presets",
        target: SearchTarget::ThemePresets,
        title: SearchTitle::Runtime(Text::ThemePresets),
        tab_label: Text::ThemeTab,
        icon: IconName::Palette,
        keywords_zh: "主题 预设 深色 浅色 fluent nilesoft 午夜玻璃 外观 图标包 图标大小 svg png ico",
        keywords_en: "theme preset dark light fluent nilesoft midnight glass appearance icon pack size svg png ico",
    },
    SearchEntry {
        id: "search-theme-material",
        target: SearchTarget::ThemeMaterial,
        title: SearchTitle::Runtime(Text::MaterialAndSize),
        tab_label: Text::ThemeTab,
        icon: IconName::Monitor,
        keywords_zh: "亚克力 云母 透明 纯色 背景 不透明度 圆角 宽度 行高 字体 字号 原生字体 系统字体 阴影 材质",
        keywords_en: "acrylic mica transparent solid backdrop opacity corner radius width height font font size native font system font shadow material",
    },
    SearchEntry {
        id: "search-theme-colors",
        target: SearchTarget::ThemeColors,
        title: SearchTitle::Runtime(Text::MenuColors),
        tab_label: Text::ThemeTab,
        icon: IconName::Palette,
        keywords_zh: "色彩 颜色 强调色 底色 边框 文字 悬停 hex 十六进制",
        keywords_en: "color accent surface background border foreground hover hex",
    },
    SearchEntry {
        id: "search-theme-icons",
        target: SearchTarget::ThemeIcons,
        title: SearchTitle::Runtime(Text::Icon),
        tab_label: Text::ThemeTab,
        icon: IconName::Palette,
        keywords_zh: "图标 图标包 svg png ico icon pack size variant",
        keywords_en: "theme appearance icons icon pack svg png ico size variant",
    },
    SearchEntry {
        id: "search-theme-behavior",
        target: SearchTarget::ThemeBehavior,
        title: SearchTitle::Runtime(Text::MenuBehavior),
        tab_label: Text::ThemeTab,
        icon: IconName::Search,
        keywords_zh: "键入搜索 菜单交互 快捷操作栏",
        keywords_en: "type to search interaction quick bar behavior",
    },
    SearchEntry {
        id: "search-system-integration",
        target: SearchTarget::SystemIntegration,
        title: SearchTitle::Runtime(Text::ExplorerIntegration),
        tab_label: Text::SystemTab,
        icon: IconName::Plug,
        keywords_zh: "资源管理器 hook com 注册 注销 重启 经典菜单 win11 托盘 管道 ipc 开机自启 自启动 登录启动 清理 解锁 一键清理 版本不匹配 切换到当前版本",
        keywords_en: "explorer hook com register unregister restart classic menu win11 tray pipe ipc startup autostart cleanup unlock mismatch switch version",
    },
    SearchEntry {
        id: "search-system-renderer",
        target: SearchTarget::SystemRenderer,
        title: SearchTitle::Runtime(Text::MenuRenderer),
        tab_label: Text::SystemTab,
        icon: IconName::Monitor,
        keywords_zh: "菜单渲染器 渲染 win32 原生 试用 gpui 零图形栈 透明 图标包 虚拟目录 unc 读屏 回退",
        keywords_en: "menu renderer render win32 native trial gpui zero graphics transparency icon pack virtual folder unc screen reader fallback",
    },
    SearchEntry {
        id: "search-system-file-menu",
        target: SearchTarget::SystemFileMenu,
        title: SearchTitle::FileMenu(FileMenuText::SectionTitle),
        tab_label: Text::SystemTab,
        icon: IconName::Scissors,
        keywords_zh: "文件菜单加速 文件菜单 文件组 自定义优先 自定义首屏 快速首帧 内置分组 文档 图片 压缩包 文件夹 多选 多选优先 慢菜单 自动学习 快速菜单 轻量图标 高级扩展名 扩展名 custom_first custom-first :documents :images :archives :folders :multi :slow fast_menu light_icon",
        keywords_en: "file menu acceleration file menu custom first custom-first extensions built-in groups documents images archives folders multi-select multi selection slow learning fast menu light icon advanced extensions custom_first :documents :images :archives :folders :multi :slow fast_menu light_icon",
    },
    SearchEntry {
        id: "search-system-taskbar",
        target: SearchTarget::SystemTaskbar,
        title: SearchTitle::Runtime(Text::TaskbarBlank),
        tab_label: Text::SystemTab,
        icon: IconName::AppWindow,
        keywords_zh: "任务栏 空白处 右键 ctrl",
        keywords_en: "taskbar empty space right click ctrl",
    },
    SearchEntry {
        id: "search-system-bypass",
        target: SearchTarget::SystemBypass,
        title: SearchTitle::Runtime(Text::BypassKey),
        tab_label: Text::SystemTab,
        icon: IconName::Shield,
        keywords_zh: "绕过键 快捷键 临时原菜单 win shift alt ctrl",
        keywords_en: "bypass escape key shortcut original menu win shift alt ctrl",
    },
    SearchEntry {
        id: "search-system-diagnostics",
        target: SearchTarget::SystemDiagnostics,
        title: SearchTitle::Runtime(Text::AdvancedDiagnostics),
        tab_label: Text::SystemTab,
        icon: IconName::Info,
        keywords_zh: "排除列表 进程 窗口类名 响应时间 耗时 统计 诊断 立即重试接管",
        keywords_en: "exclusions process executable window class response timing diagnostics retry",
    },
    SearchEntry {
        id: "search-system-config",
        target: SearchTarget::SystemConfig,
        title: SearchTitle::Runtime(Text::ConfigAndMaintenance),
        tab_label: Text::SystemTab,
        icon: IconName::FolderOpen,
        keywords_zh: "配置文件 文件夹 重置 默认 备份 复制 toml",
        keywords_en: "config file folder reset defaults backup copy toml",
    },
    SearchEntry {
        id: "search-history",
        target: SearchTarget::SystemHistory,
        title: SearchTitle::Runtime(Text::ConfigHistory),
        tab_label: Text::SystemTab,
        icon: IconName::FileText,
        keywords_zh: "配置历史 备份 恢复 撤销 重做 导出配置包",
        keywords_en: "undo redo restore recover backup export bundle",
    },
    SearchEntry {
        id: "search-system-updates",
        target: SearchTarget::SystemUpdates,
        title: SearchTitle::Runtime(Text::SoftwareUpdates),
        tab_label: Text::SystemTab,
        icon: IconName::Cloud,
        keywords_zh: "软件更新 检查更新 升级 下载 安装 版本 github 发布 sha256",
        keywords_en: "software updates check update upgrade download install version github release sha256",
    },
    SearchEntry {
        id: "search-system-modules",
        target: SearchTarget::SystemModules,
        title: SearchTitle::Runtime(Text::Modules),
        tab_label: Text::SystemTab,
        icon: IconName::FileText,
        keywords_zh: "模块 imports 拆分 引用 批量复制示例",
        keywords_en: "modules imports split detach batch copy example",
    },
    SearchEntry {
        id: "search-system-import",
        target: SearchTarget::SystemImportToml,
        title: SearchTitle::Runtime(Text::ImportToml),
        tab_label: Text::SystemTab,
        icon: IconName::Code,
        keywords_zh: "导入 导出 编辑 草稿 toml",
        keywords_en: "import export edit draft toml",
    },
];

pub(super) fn search_settings(query: &str) -> Vec<&'static SearchEntry> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .filter(|token| !token.is_empty())
        .collect();
    if tokens.is_empty() {
        return Vec::new();
    }
    ENTRIES
        .iter()
        .filter(|entry| {
            let zh_title = entry.title.get(UiLocale::ZhCn).to_lowercase();
            let en_title = entry.title.get(UiLocale::EnUs).to_lowercase();
            let zh_tab = entry.tab_label.get(UiLocale::ZhCn).to_lowercase();
            let en_tab = entry.tab_label.get(UiLocale::EnUs).to_lowercase();
            let kw_zh = entry.keywords_zh.to_lowercase();
            let kw_en = entry.keywords_en.to_lowercase();
            tokens.iter().all(|token| {
                zh_title.contains(token)
                    || en_title.contains(token)
                    || zh_tab.contains(token)
                    || en_tab.contains(token)
                    || kw_zh.contains(token)
                    || kw_en.contains(token)
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_or_whitespace_queries_return_no_results() {
        assert!(search_settings("").is_empty());
        assert!(search_settings("   \t\n ").is_empty());
    }

    #[test]
    fn finds_scene_history_and_rule_checks() {
        for (query, target) in [
            ("极简", SearchTarget::ItemsScene),
            ("development", SearchTarget::ItemsScene),
            ("撤销", SearchTarget::SystemHistory),
            ("restore backup", SearchTarget::SystemHistory),
            ("智能规则检查", SearchTarget::NativeRules),
            ("retry", SearchTarget::SystemDiagnostics),
        ] {
            assert!(
                search_settings(query)
                    .iter()
                    .any(|item| item.target == target),
                "{query}"
            );
        }
    }

    #[test]
    fn matches_bilingual_keywords_and_multi_token_queries() {
        let acrylic = search_settings("acrylic");
        assert!(
            acrylic
                .iter()
                .any(|e| e.target == SearchTarget::ThemeMaterial)
        );

        let zh_acrylic = search_settings("亚克力 圆角");
        assert!(
            zh_acrylic
                .iter()
                .any(|e| e.target == SearchTarget::ThemeMaterial)
        );
        for query in [
            "字体",
            "字号",
            "原生字体",
            "系统字体",
            "font",
            "font size",
            "native font",
            "system font",
        ] {
            assert!(
                search_settings(query)
                    .iter()
                    .any(|entry| entry.target == SearchTarget::ThemeMaterial),
                "{query}"
            );
        }

        let taskbar = search_settings("任务栏");
        assert!(
            taskbar
                .iter()
                .any(|e| e.target == SearchTarget::SystemTaskbar)
        );

        let toml = search_settings("import toml");
        assert!(
            toml.iter()
                .any(|e| e.target == SearchTarget::SystemImportToml)
        );

        let classic = search_settings("classic menu");
        assert!(
            classic
                .iter()
                .any(|e| e.target == SearchTarget::SystemIntegration)
        );

        for query in ["开机自启", "自启动", "startup", "清理", "解锁", "cleanup"] {
            assert!(
                search_settings(query)
                    .iter()
                    .any(|e| e.target == SearchTarget::SystemIntegration),
                "{query}"
            );
        }
    }

    #[test]
    fn finds_the_menu_renderer_control_in_both_languages() {
        for query in [
            "渲染器",
            "菜单渲染器",
            "renderer",
            "win32 native",
            "win32 trial gpui",
            "零图形栈",
            "screen reader fallback",
        ] {
            assert!(
                search_settings(query)
                    .iter()
                    .any(|entry| entry.target == SearchTarget::SystemRenderer),
                "{query}"
            );
        }
        assert_eq!(SearchTarget::SystemRenderer.tab(), Tab::System);
    }

    #[test]
    fn finds_software_updates_in_both_languages() {
        for query in [
            "软件更新",
            "检查更新",
            "升级",
            "software updates",
            "check update",
            "upgrade sha256",
        ] {
            assert!(
                search_settings(query)
                    .iter()
                    .any(|entry| entry.target == SearchTarget::SystemUpdates),
                "{query}"
            );
        }
        assert_eq!(SearchTarget::SystemUpdates.tab(), Tab::System);
    }

    #[test]
    fn finds_file_menu_acceleration_in_both_languages() {
        for query in [
            "文件菜单加速",
            "自定义优先",
            "快速菜单",
            "轻量图标",
            "文件组",
            "多选",
            "多选优先",
            "慢菜单",
            "custom_first",
            "custom-first",
            ":folders",
            ":multi",
            ":slow",
            "fast_menu",
            "light_icon",
            "fast menu",
            "light icon",
            "multi-select",
            "multi selection",
            "file menu acceleration",
        ] {
            assert!(
                search_settings(query)
                    .iter()
                    .any(|entry| entry.target == SearchTarget::SystemFileMenu),
                "{query}"
            );
        }
        assert_eq!(SearchTarget::SystemFileMenu.tab(), Tab::System);
        let entry = search_settings("文件菜单加速")
            .into_iter()
            .find(|entry| entry.target == SearchTarget::SystemFileMenu)
            .unwrap();
        assert!(entry.title.get(UiLocale::ZhCn).contains("文件菜单加速"));
        assert!(entry.title.get(UiLocale::EnUs).contains("File Menu"));
    }
}
