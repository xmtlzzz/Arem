//! GPUI-facing translations.
//!
//! The translations and the renderer-neutral [`RuntimeMessage`] live in
//! `arem_runtime::message`. This module only adds the GPUI `SharedString`
//! bridge and component-locale synchronization, so Studio and the headless Win32
//! runtime can never drift apart.

use arem_core::UiLocale;
use gpui_kit::SharedString;

pub(crate) use arem_runtime::message::{
    RuntimeMessage, RuntimeText as Text, builtin_label, enable_quick_action, open_with_name,
    option_labels, run_count, selected_count,
};

#[derive(Clone, Debug)]
pub(crate) enum Message {
    Text(Text),
    Verbatim(SharedString),
    Bilingual { zh: SharedString, en: SharedString },
}

impl Message {
    pub(crate) fn bilingual(format: impl Fn(UiLocale) -> String) -> Self {
        Self::Bilingual {
            zh: format(UiLocale::ZhCn).into(),
            en: format(UiLocale::EnUs).into(),
        }
    }

    pub(crate) fn get(&self, locale: UiLocale) -> SharedString {
        match self {
            Self::Text(text) => text.get(locale).into(),
            Self::Verbatim(text) => text.clone(),
            Self::Bilingual { zh, en } => match locale {
                UiLocale::ZhCn => zh.clone(),
                UiLocale::EnUs => en.clone(),
            },
        }
    }
}

impl From<Text> for Message {
    fn from(text: Text) -> Self {
        Self::Text(text)
    }
}

impl From<String> for Message {
    fn from(text: String) -> Self {
        Self::Verbatim(text.into())
    }
}

/// Lossless bridge from the shared runtime message type to the GPUI one.
impl From<RuntimeMessage> for Message {
    fn from(message: RuntimeMessage) -> Self {
        match message {
            RuntimeMessage::Text(text) => Self::Text(text),
            RuntimeMessage::Verbatim(text) => Self::Verbatim(text.into()),
            RuntimeMessage::Bilingual { zh, en } => Self::Bilingual {
                zh: zh.into(),
                en: en.into(),
            },
        }
    }
}

pub(crate) fn sync_component_locale(locale: UiLocale) {
    gpui_kit::component::set_locale(match locale {
        UiLocale::ZhCn => "zh-CN",
        UiLocale::EnUs => "en",
    });
}

/// Bilingual copy for Studio's File Menu Acceleration section. The shared
/// [`Text`] enum lives in `arem-runtime`; app-only Studio labels stay here so
/// both languages are reviewed and tested together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileMenuText {
    SectionTitle,
    SectionDescription,
    CustomFirstTitle,
    CustomFirstHint,
    CustomExtensionsLabel,
    CustomExtensionsNote,
    BuiltinDocuments,
    BuiltinDocumentsHint,
    BuiltinImages,
    BuiltinImagesHint,
    BuiltinArchives,
    BuiltinArchivesHint,
    BuiltinFolders,
    BuiltinFoldersHint,
    BuiltinMulti,
    BuiltinMultiHint,
    BuiltinSlow,
    BuiltinSlowHint,
    CustomFirstOff,
    CustomFirstOn,
    AdvancedTitle,
    AdvancedDescription,
    AdvancedRequirement,
    ExtensionInputHint,
    FastMenuLabel,
    FastMenuNote,
    LightIconLabel,
    LightIconNote,
}

impl FileMenuText {
    #[cfg(test)]
    pub(crate) const ALL: &[Self] = &[
        Self::SectionTitle,
        Self::SectionDescription,
        Self::CustomFirstTitle,
        Self::CustomFirstHint,
        Self::CustomExtensionsLabel,
        Self::CustomExtensionsNote,
        Self::BuiltinDocuments,
        Self::BuiltinDocumentsHint,
        Self::BuiltinImages,
        Self::BuiltinImagesHint,
        Self::BuiltinArchives,
        Self::BuiltinArchivesHint,
        Self::BuiltinFolders,
        Self::BuiltinFoldersHint,
        Self::BuiltinMulti,
        Self::BuiltinMultiHint,
        Self::BuiltinSlow,
        Self::BuiltinSlowHint,
        Self::CustomFirstOff,
        Self::CustomFirstOn,
        Self::AdvancedTitle,
        Self::AdvancedDescription,
        Self::AdvancedRequirement,
        Self::ExtensionInputHint,
        Self::FastMenuLabel,
        Self::FastMenuNote,
        Self::LightIconLabel,
        Self::LightIconNote,
    ];

    pub(crate) fn get(self, locale: UiLocale) -> &'static str {
        match self {
            Self::SectionTitle => match locale {
                UiLocale::ZhCn => "文件菜单加速",
                UiLocale::EnUs => "File Menu Acceleration",
            },
            Self::SectionDescription => match locale {
                UiLocale::ZhCn => {
                    "为常用文件类型先展示自定义菜单，或延迟读取完整系统菜单并跳过自绘图标。"
                }
                UiLocale::EnUs => {
                    "Show custom commands first for common file types, or defer the full native menu and skip owner-draw icons."
                }
            },
            Self::CustomFirstTitle => match locale {
                UiLocale::ZhCn => "自定义优先（custom_first_extensions）",
                UiLocale::EnUs => "Custom first (custom_first_extensions)",
            },
            Self::CustomFirstHint => match locale {
                UiLocale::ZhCn => {
                    "命中文件先显示匹配的自定义命令和「完整菜单」入口，点击入口或按住 Shift 右键再展开完整系统菜单。条目为空时此功能关闭。"
                }
                UiLocale::EnUs => {
                    "Matching files show custom commands and a Full Menu entry first; click it or hold Shift while right-clicking to expand the full system menu. The feature stays off while the list is empty."
                }
            },
            Self::CustomExtensionsLabel => match locale {
                UiLocale::ZhCn => "自定义扩展名",
                UiLocale::EnUs => "Custom extensions",
            },
            Self::CustomExtensionsNote => match locale {
                UiLocale::ZhCn => {
                    "用逗号、分号、空格或换行分隔（如 txt, md, json）；自动裁剪空白、去掉前导点并按大小写不敏感去重。已勾选的内置标记和未识别的 :token 会保留。"
                }
                UiLocale::EnUs => {
                    "Separate with commas, semicolons, spaces, or newlines (e.g. txt, md, json). Whitespace is trimmed, a leading dot is stripped, and duplicates are removed case-insensitively. Selected built-in tokens and unknown :tokens are preserved."
                }
            },
            Self::BuiltinDocuments => match locale {
                UiLocale::ZhCn => ":documents · 文档",
                UiLocale::EnUs => ":documents · Documents",
            },
            Self::BuiltinDocumentsHint => match locale {
                UiLocale::ZhCn => "文档类：txt、md、pdf、docx、xlsx、pptx 等扩展名",
                UiLocale::EnUs => "Documents: txt, md, pdf, docx, xlsx, pptx and more",
            },
            Self::BuiltinImages => match locale {
                UiLocale::ZhCn => ":images · 图片",
                UiLocale::EnUs => ":images · Images",
            },
            Self::BuiltinImagesHint => match locale {
                UiLocale::ZhCn => "图片类：png、jpg、jpeg、webp、gif、bmp 等扩展名",
                UiLocale::EnUs => "Images: png, jpg, jpeg, webp, gif, bmp and more",
            },
            Self::BuiltinArchives => match locale {
                UiLocale::ZhCn => ":archives · 压缩包",
                UiLocale::EnUs => ":archives · Archives",
            },
            Self::BuiltinArchivesHint => match locale {
                UiLocale::ZhCn => "压缩包类：zip、rar、7z、tar、gz 等扩展名",
                UiLocale::EnUs => "Archives: zip, rar, 7z, tar, gz and more",
            },
            Self::BuiltinFolders => match locale {
                UiLocale::ZhCn => ":folders · 文件夹",
                UiLocale::EnUs => ":folders · Folders",
            },
            Self::BuiltinFoldersHint => match locale {
                UiLocale::ZhCn => "普通本地文件夹：显式启用后单个常规本地文件夹走自定义首屏",
                UiLocale::EnUs => {
                    "Local folders: opt in to show custom-first for a single regular local folder"
                }
            },
            Self::BuiltinMulti => match locale {
                UiLocale::ZhCn => ":multi · 多选",
                UiLocale::EnUs => ":multi · Multi-select",
            },
            Self::BuiltinMultiHint => match locale {
                UiLocale::ZhCn => {
                    "多选优先：在资源管理器选中 2–64 个常规本地文件/文件夹时显示自定义菜单；跳过 UNC、链接、快捷方式、重解析点和未验证项目"
                }
                UiLocale::EnUs => {
                    "Multi-select: show custom-first for 2–64 regular local files/folders in Explorer; skips UNC, links, shortcuts, reparse points and unverified items"
                }
            },
            Self::BuiltinSlow => match locale {
                UiLocale::ZhCn => ":slow · 慢菜单学习",
                UiLocale::EnUs => ":slow · Slow learning",
            },
            Self::BuiltinSlowHint => match locale {
                UiLocale::ZhCn => "本会话慢菜单自动学习：检测到菜单等待 ≥ 200 ms 后记住该扩展名",
                UiLocale::EnUs => {
                    "Session slow-menu learning: remembers an extension after the menu waits ≥ 200 ms"
                }
            },
            Self::CustomFirstOff => match locale {
                UiLocale::ZhCn => "已关闭 · 完整菜单",
                UiLocale::EnUs => "Off · Full menu",
            },
            Self::CustomFirstOn => match locale {
                UiLocale::ZhCn => "已启用 · 自定义优先",
                UiLocale::EnUs => "On · Custom first",
            },
            Self::AdvancedTitle => match locale {
                UiLocale::ZhCn => "快速菜单与轻量图标",
                UiLocale::EnUs => "Fast menu & light icons",
            },
            Self::AdvancedDescription => match locale {
                UiLocale::ZhCn => "高级扩展名策略（fast_menu_extensions / light_icon_extensions）",
                UiLocale::EnUs => {
                    "Advanced extension strategies (fast_menu_extensions / light_icon_extensions)"
                }
            },
            Self::AdvancedRequirement => match locale {
                UiLocale::ZhCn => {
                    "两项仅在使用 Win32 原生渲染器（native_renderer = \"enabled\"）且启用系统原生菜单项（show_native_items = true）时生效；同一扩展名同时命中 custom_first_extensions 时，以自定义优先为准。"
                }
                UiLocale::EnUs => {
                    "Both apply only with the Win32 native renderer (native_renderer = \"enabled\") and native shell items enabled (show_native_items = true). When an extension also matches custom_first_extensions, custom-first takes precedence."
                }
            },
            Self::ExtensionInputHint => match locale {
                UiLocale::ZhCn => {
                    "用逗号、分号、空格或换行分隔；忽略大小写和开头的一个点，每项最多 32 个，仅接受 1–16 个 ASCII 字母、数字、下划线或连字符，不支持通配符。"
                }
                UiLocale::EnUs => {
                    "Separate with commas, semicolons, spaces, or newlines; case-insensitive with one optional leading dot, up to 32 entries, each 1–16 ASCII letters, digits, underscores, or hyphens; no wildcards."
                }
            },
            Self::FastMenuLabel => match locale {
                UiLocale::ZhCn => "快速菜单扩展名（fast_menu_extensions）",
                UiLocale::EnUs => "Fast menu extensions (fast_menu_extensions)",
            },
            Self::FastMenuNote => match locale {
                UiLocale::ZhCn => {
                    "首屏展示自定义项与「系统菜单」入口，展开时才读取原生菜单；需要配置中有已启用的自定义命令，首次展开可能变慢。"
                }
                UiLocale::EnUs => {
                    "Shows custom items and a System Menu entry first, querying native commands only on expansion. Requires enabled custom items; the first expansion can be slower."
                }
            },
            Self::LightIconLabel => match locale {
                UiLocale::ZhCn => "轻图标扩展名（light_icon_extensions）",
                UiLocale::EnUs => "Light icon extensions (light_icon_extensions)",
            },
            Self::LightIconNote => match locale {
                UiLocale::ZhCn => {
                    "保留普通布局、位图和选中状态，对未勾选的原生项跳过自绘图标回调；部分第三方图标可能缺失。"
                }
                UiLocale::EnUs => {
                    "Keeps the normal layout, bitmaps, and selection state while skipping owner-draw icon callbacks for unchecked native items; some third-party icons may be missing."
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_studio_strings_have_distinct_nonempty_translations() {
        for &text in Text::ALL {
            let zh = text.get(UiLocale::ZhCn);
            let en = text.get(UiLocale::EnUs);
            assert!(!zh.trim().is_empty(), "{text:?} in Chinese");
            assert!(!en.trim().is_empty(), "{text:?} in English");
            assert_ne!(zh, en, "{text:?}");
        }
    }

    #[test]
    fn runtime_messages_bridge_without_changing_text() {
        let runtime = RuntimeMessage::bilingual(|locale| match locale {
            UiLocale::ZhCn => "中文".to_owned(),
            UiLocale::EnUs => "English".to_owned(),
        });
        let message: Message = runtime.into();
        assert_eq!(message.get(UiLocale::ZhCn).to_string().as_str(), "中文");
        assert_eq!(message.get(UiLocale::EnUs).to_string().as_str(), "English");
        let message: Message = RuntimeMessage::from(Text::File).into();
        assert_eq!(
            message.get(UiLocale::EnUs).to_string().as_str(),
            Text::File.get(UiLocale::EnUs)
        );
    }

    #[test]
    fn file_menu_strings_are_bilingual_and_nonempty() {
        for &text in FileMenuText::ALL {
            let zh = text.get(UiLocale::ZhCn);
            let en = text.get(UiLocale::EnUs);
            assert!(!zh.trim().is_empty(), "{text:?} in Chinese");
            assert!(!en.trim().is_empty(), "{text:?} in English");
            assert_ne!(zh, en, "{text:?}");
        }
    }
}
