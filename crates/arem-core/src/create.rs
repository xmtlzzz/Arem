//! Creation is a request for the host. Resolving a menu never touches disk.
use crate::{
    ExecutionError, ItemAction, MenuContext, TargetKind,
    eval::{drive_root, unc_root},
};

pub fn destination(ctx: &MenuContext) -> Option<&str> {
    if !ctx.paths.is_empty()
        || !matches!(
            ctx.targets.as_slice(),
            [TargetKind::Background | TargetKind::Desktop]
        )
    {
        return None;
    }
    let dir = ctx.directory.as_deref()?;
    drive_root(dir).or_else(|| unc_root(dir))?;
    Some(dir)
}

impl ItemAction {
    pub fn is_creation(&self) -> bool {
        matches!(self, Self::CreateFile { .. } | Self::CreateFolder { .. })
    }

    pub fn validate_creation(&self) -> Result<(), &'static str> {
        match self {
            Self::CreateFile { name, .. } | Self::CreateFolder { name } => {
                example_name(name).map(drop)
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Creation {
    pub directory: String,
    pub name: String,
    /// None for a folder. For files, keep the literal contents, even when empty.
    pub content: Option<String>,
}

impl Creation {
    pub(crate) fn new(
        ctx: &MenuContext,
        name: &str,
        content: Option<&str>,
    ) -> Result<Self, ExecutionError> {
        let directory = destination(ctx).ok_or(ExecutionError::InvalidCreation(
            "Choose the background of a filesystem folder or desktop",
        ))?;
        example_name(name).map_err(ExecutionError::InvalidCreation)?;
        Ok(Self {
            directory: directory.to_owned(),
            name: name.to_owned(),
            content: content.map(str::to_owned),
        })
    }
}

pub fn example_name(pattern: &str) -> Result<String, &'static str> {
    render_name(
        pattern,
        "2026-01-02",
        "150405",
        "12345678-1234-1234-1234-123456789abc",
    )
}

pub fn render_name(
    pattern: &str,
    date: &str,
    time: &str,
    guid: &str,
) -> Result<String, &'static str> {
    if pattern.len() > 1020 {
        return Err("Name template too long");
    }
    let name = pattern
        .replace("{date}", date)
        .replace("{time}", time)
        .replace("{guid}", guid);
    if name.contains(['{', '}']) {
        return Err("Supported placeholders: {date}, {time}, {guid}");
    }
    validate_leaf(&name)?;
    Ok(name)
}

pub fn validate_leaf(name: &str) -> Result<(), &'static str> {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name.encode_utf16().count() > 255
        || name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        return Err("Enter a single valid Windows name, up to 255 UTF-16 units");
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    {
        return Err("Reserved Windows device name");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExecutionOutcome, execute_custom_action};

    #[test]
    fn leaf_names_block_paths_streams_and_devices() {
        for bad in [
            "",
            ".",
            "..",
            "../x",
            r"..\a",
            r"C:\a",
            "f.txt:stream",
            "nul.txt",
            "COM1 .zip",
            "lpt²",
            "conout$",
            "a.",
            "x ",
            "a\0b",
            "{unknown}",
            "a?b",
        ] {
            assert!(example_name(bad).is_err(), "{bad}");
        }
        assert!(example_name(&"🦀".repeat(128)).is_err());
        assert!(example_name(&"a".repeat(255)).is_ok());
        assert_eq!(
            example_name("笔记-{date}-{time}.md").unwrap(),
            "笔记-2026-01-02-150405.md"
        );
        assert_eq!(example_name("{guid}").unwrap().len(), 36);
    }

    #[test]
    fn requests_are_scoped_and_content_is_literal() {
        let action = ItemAction::CreateFile {
            name: "new.txt".into(),
            content: "@clipboard {date} @env.PATH".into(),
        };
        let mut ctx = MenuContext::sample_background();
        let request = |ctx: &MenuContext| execute_custom_action(&action, ctx, Some("sensitive"));
        let ExecutionOutcome::CreateRequested(plan) = request(&ctx).unwrap() else {
            panic!()
        };
        assert_eq!(plan.content.as_deref(), Some("@clipboard {date} @env.PATH"));
        ctx.targets = vec![TargetKind::Desktop];
        assert!(request(&ctx).is_ok());
        ctx.directory = Some("relative".into());
        assert!(request(&ctx).is_err());
        ctx.directory = Some(r"\\server\share\folder".into());
        assert!(request(&ctx).is_ok());
        ctx.paths.push("file.txt".into());
        assert!(request(&ctx).is_err());
        assert!(request(&MenuContext::sample_file()).is_err());
        assert!(request(&MenuContext::sample_folder()).is_err());
    }
}
