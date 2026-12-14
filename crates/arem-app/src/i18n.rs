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

#[derive(Debug)]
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
}
