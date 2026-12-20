//! Expansion and execution of custom actions. Desktop dispatch lives in the platform layer.

use std::io;
use std::process::Command;

use thiserror::Error;

use crate::config::{BuiltinCommand, ItemAction, ShellKind};
use crate::context::MenuContext;
use crate::eval::{
    Evaluation, expand_template, extension, file_name, path_directory, selected_directory, stem,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandPlan {
    pub program: String,
    pub args: Vec<String>,
    pub working_dir: Option<String>,
    pub admin: bool,
    pub hidden: bool,
    cmd_script: bool,
    env: Vec<(String, String)>,
}

impl CommandPlan {
    pub fn env(&self) -> &[(String, String)] {
        &self.env
    }

    /// Formats the argument tail accepted by ShellExecuteW.
    pub fn windows_parameters(&self) -> String {
        if self.cmd_script
            && let Some((script, switches)) = self.args.split_last()
        {
            // cmd /S strips the pair of quotes around the entire script, keeping inner quotes.
            return format!("{} \"{script}\"", switches.join(" "));
        }
        self.args
            .iter()
            .map(|arg| quote_windows_argument(arg, false))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionOutcome {
    FolderRequested(String),
    CreateRequested(crate::create::Creation),
    Launched(String),
    CopyRequested(String),
    OpenUrlRequested(String),
    BuiltinRequested(BuiltinCommand),
}

#[derive(Debug, Error)]
pub enum ExecutionError {
    #[error("this command requires a filesystem target")]
    FilesystemRequired,
    #[error("{0}")]
    InvalidCreation(&'static str),
    #[error("the launch program is empty")]
    EmptyProgram,
    #[error("{0} requires an elevated launch via the platform dispatcher")]
    ElevationRequired(String),
    #[error("could not start {program}: {source}")]
    Launch {
        program: String,
        #[source]
        source: io::Error,
    },
}

impl ItemAction {
    pub(crate) fn supports_virtual(&self) -> bool {
        use BuiltinCommand::*;
        !matches!(
            self,
            Self::CreateFile { .. }
                | Self::CreateFolder { .. }
                | Self::Launch { for_each: true, .. }
                | Self::Builtin {
                    command: ChangeExtension
                        | AddFilePrefix
                        | AddFileSuffix
                        | ReplaceFileText
                        | NumberFiles
                        | CopyToFolder
                        | MoveToFolder
                        | OpenShortcutLocation
                        | FileSha256
                        | CopyPaths
                        | CopyPosixPaths
                        | CopyFileNames,
                }
        )
    }
}

/// Returns one plan per launch. An argument consisting of `@sel.paths` passes each path
/// as a separate process argument. `for_each` expands variables against each selected path.
pub fn build_command_plan(
    action: &ItemAction,
    ctx: &MenuContext,
    clipboard: Option<&str>,
) -> Result<Vec<CommandPlan>, ExecutionError> {
    if ctx.is_virtual() && !action.supports_virtual() {
        return Err(ExecutionError::FilesystemRequired);
    }
    match action {
        ItemAction::Launch {
            program,
            args,
            working_dir,
            admin,
            hidden,
            for_each,
        } => {
            let plan = |ctx: &MenuContext| {
                let eval = Evaluation::new(ctx);
                let program = eval.expand_template(program, clipboard);
                if program.trim().is_empty() {
                    return Err(ExecutionError::EmptyProgram);
                }
                let mut expanded_args = Vec::new();
                for arg in args {
                    if arg == "@sel.paths" {
                        expanded_args.extend(ctx.paths.iter().cloned());
                    } else {
                        expanded_args.push(eval.expand_template(arg, clipboard));
                    }
                }
                Ok(CommandPlan {
                    program,
                    args: expanded_args,
                    working_dir: working_dir
                        .as_ref()
                        .map(|dir| eval.expand_template(dir, clipboard))
                        .filter(|dir| !dir.is_empty()),
                    admin: *admin,
                    hidden: *hidden,
                    cmd_script: false,
                    env: Vec::new(),
                })
            };
            if *for_each && !ctx.paths.is_empty() {
                ctx.paths
                    .iter()
                    .map(|path| {
                        plan(&MenuContext {
                            paths: vec![path.clone()],
                            directory: path_directory(path)
                                .map(str::to_owned)
                                .or_else(|| ctx.directory.clone()),
                            ..MenuContext::default()
                        })
                    })
                    .collect()
            } else {
                Ok(vec![plan(ctx)?])
            }
        }
        ItemAction::ShellCommand {
            script,
            shell,
            keep_open,
            admin,
        } => {
            let script = expand_template(script, ctx, clipboard);
            let dir = selected_directory(ctx);
            let working_dir = (!dir.is_empty()).then(|| dir.to_owned());
            let mut plan = shell_plan(script, *shell, *keep_open, *admin, working_dir);
            plan.env = shell_environment(ctx);
            Ok(vec![plan])
        }
        _ => Ok(Vec::new()),
    }
}

fn shell_environment(ctx: &MenuContext) -> Vec<(String, String)> {
    let path = ctx.paths.first().map_or("", String::as_str);
    let mut env = vec![
        ("AREM_SEL_PATH".into(), path.to_owned()),
        ("AREM_SEL_DIR".into(), selected_directory(ctx).to_owned()),
        ("AREM_SEL_NAME".into(), file_name(path).to_owned()),
        ("AREM_SEL_STEM".into(), stem(path).to_owned()),
        ("AREM_SEL_EXT".into(), extension(path).to_owned()),
        ("AREM_SEL_COUNT".into(), ctx.selection_count().to_string()),
    ];
    if ctx.paths.len() > 1 {
        env.push(("AREM_SEL_PATHS".into(), ctx.paths.join("\n")));
    }
    env
}

fn shell_plan(
    script: String,
    shell: ShellKind,
    keep_open: bool,
    admin: bool,
    working_dir: Option<String>,
) -> CommandPlan {
    let (program, args) = match shell {
        ShellKind::Cmd => (
            "cmd.exe",
            vec![
                "/D".into(),
                "/S".into(),
                if keep_open { "/K" } else { "/C" }.into(),
                script,
            ],
        ),
        ShellKind::PowerShell | ShellKind::WindowsTerminal => {
            let mut args = Vec::new();
            let program = if shell == ShellKind::WindowsTerminal {
                args.push("new-tab".into());
                if let Some(dir) = &working_dir {
                    args.extend(["-d".into(), dir.replace(';', "\\;")]);
                }
                args.push("powershell.exe".into());
                "wt.exe"
            } else {
                "powershell.exe"
            };
            args.extend(["-NoLogo".into(), "-NoProfile".into()]);
            if keep_open {
                args.push("-NoExit".into());
            }
            // Pass quotes and command separators unchanged through both native argument parsers.
            args.extend(["-EncodedCommand".into(), encode_powershell(&script)]);
            (program, args)
        }
    };
    CommandPlan {
        program: program.into(),
        args,
        working_dir,
        admin,
        hidden: false,
        cmd_script: shell == ShellKind::Cmd,
        env: Vec::new(),
    }
}

fn encode_powershell(script: &str) -> String {
    const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<_> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        encoded.push(BASE64[usize::from(a >> 2)] as char);
        encoded.push(BASE64[usize::from(((a & 3) << 4) | (b >> 4))] as char);
        encoded.push(if chunk.len() > 1 {
            BASE64[usize::from(((b & 15) << 2) | (c >> 6))] as char
        } else {
            '='
        });
        encoded.push(if chunk.len() > 2 {
            BASE64[usize::from(c & 63)] as char
        } else {
            '='
        });
    }
    encoded
}

/// Splits an argument line using Windows double-quote escapes and literal single-quoted text.
pub fn split_args_line(line: &str) -> Vec<String> {
    let mut chars = line.chars().peekable();
    let mut args = Vec::new();
    while chars.peek().is_some() {
        if chars.next_if(|ch| ch.is_whitespace()).is_some() {
            continue;
        }
        let mut arg = String::new();
        let mut quote = None;
        while let Some(ch) = chars.next() {
            match (quote, ch) {
                (None, ch) if ch.is_whitespace() => break,
                (None | Some('"'), '\\') => {
                    let mut backslashes = 1;
                    while chars.next_if_eq(&'\\').is_some() {
                        backslashes += 1;
                    }
                    // Only a following double quote gives backslashes escape semantics.
                    if chars.peek() == Some(&'"') {
                        arg.extend(std::iter::repeat_n('\\', backslashes / 2));
                        if !backslashes.is_multiple_of(2) {
                            chars.next();
                            arg.push('"');
                        }
                    } else {
                        arg.extend(std::iter::repeat_n('\\', backslashes));
                    }
                }
                (Some('"'), '"') if chars.next_if_eq(&'"').is_some() => arg.push('"'),
                (Some(open), ch) if ch == open => quote = None,
                (None, '"' | '\'') => quote = Some(ch),
                _ => arg.push(ch),
            }
        }
        args.push(arg);
    }
    args
}

pub fn join_args_line(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            let needs_quotes = arg.chars().any(|ch| ch == '\'' || ch.is_whitespace());
            quote_windows_argument(arg, needs_quotes)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn quote_windows_argument(arg: &str, always_quote: bool) -> String {
    if !always_quote
        && !arg.is_empty()
        && !arg
            .bytes()
            .any(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'"'))
    {
        return arg.to_owned();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        let count = if ch == '"' {
            backslashes * 2 + 1
        } else {
            backslashes
        };
        quoted.extend(std::iter::repeat_n('\\', count));
        quoted.push(ch);
        backslashes = 0;
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

pub fn launch_command(plan: &CommandPlan) -> Result<(), ExecutionError> {
    if plan.admin {
        return Err(ExecutionError::ElevationRequired(plan.program.clone()));
    }
    let mut process = Command::new(&plan.program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        if plan.hidden {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            process.creation_flags(CREATE_NO_WINDOW);
        }
        if plan.cmd_script {
            process.raw_arg(plan.windows_parameters());
        } else {
            process.args(&plan.args);
        }
    }
    #[cfg(not(windows))]
    process.args(&plan.args);

    if let Some(dir) = &plan.working_dir {
        process.current_dir(dir);
    }
    for (key, value) in plan.env() {
        process.env(key, value);
    }
    process
        .spawn()
        .map(drop)
        .map_err(|source| ExecutionError::Launch {
            program: plan.program.clone(),
            source,
        })
}

pub fn execute_custom_action(
    action: &ItemAction,
    ctx: &MenuContext,
    clipboard: Option<&str>,
) -> Result<ExecutionOutcome, ExecutionError> {
    execute_custom_action_with(action, ctx, clipboard, launch_command)
}

/// Supplies launch plans to a caller that can handle platform requirements such as elevation.
pub fn execute_custom_action_with<E: From<ExecutionError>>(
    action: &ItemAction,
    ctx: &MenuContext,
    clipboard: Option<&str>,
    mut launch: impl FnMut(&CommandPlan) -> Result<(), E>,
) -> Result<ExecutionOutcome, E> {
    if ctx.is_virtual() && !action.supports_virtual() {
        return Err(ExecutionError::FilesystemRequired.into());
    }
    let expand = |text: &str| expand_template(text, ctx, clipboard);
    match action {
        // A folder path is literal data. Names can contain @sel or @env tokens.
        ItemAction::BrowseFolder { path } => Ok(ExecutionOutcome::FolderRequested(path.clone())),
        ItemAction::CreateFile { name, content } => Ok(ExecutionOutcome::CreateRequested(
            crate::create::Creation::new(ctx, name, Some(content))?,
        )),
        ItemAction::CreateFolder { name } => Ok(ExecutionOutcome::CreateRequested(
            crate::create::Creation::new(ctx, name, None)?,
        )),
        ItemAction::Launch { .. } | ItemAction::ShellCommand { .. } => {
            let plans = build_command_plan(action, ctx, clipboard)?;
            let program = plans
                .first()
                .map(|plan| plan.program.clone())
                .ok_or(ExecutionError::EmptyProgram)?;
            for plan in &plans {
                launch(plan)?;
            }
            Ok(ExecutionOutcome::Launched(program))
        }
        ItemAction::CopyText { template } => Ok(ExecutionOutcome::CopyRequested(expand(template))),
        ItemAction::OpenUrl { url } => Ok(ExecutionOutcome::OpenUrlRequested(expand(url))),
        ItemAction::Builtin { command } => {
            let text = match command {
                BuiltinCommand::CopyPaths => ctx.paths.join("\n"),
                BuiltinCommand::CopyPosixPaths => ctx.paths.join("\n").replace('\\', "/"),
                BuiltinCommand::CopyFileNames => ctx
                    .paths
                    .iter()
                    .map(|path| file_name(path))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => return Ok(ExecutionOutcome::BuiltinRequested(*command)),
            };
            Ok(ExecutionOutcome::CopyRequested(text))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_arguments_and_preserves_windows_paths() {
        assert_eq!(
            split_args_line(
                r#"--reuse-window "@sel.paths" "C:\Program Files\App\tool.exe" --dir='D:\Work Space\' "say \"hello\"" unquoted\"quote"#,
            ),
            [
                "--reuse-window",
                "@sel.paths",
                r"C:\Program Files\App\tool.exe",
                r"--dir=D:\Work Space\",
                r#"say "hello""#,
                "unquoted\"quote",
            ],
        );
        assert_eq!(
            split_args_line(r#"one "" '' "   " "a""b" "C:\some path\\" after"#),
            ["one", "", "", "   ", r#"a"b"#, r"C:\some path\", "after"],
        );
        assert!(split_args_line("").is_empty());
        assert!(split_args_line(" \t\r\n").is_empty());
    }

    #[test]
    fn joins_and_splits_arguments_without_losing_characters() {
        let args = [
            "--reuse-window",
            "@sel.paths",
            "--name=@sel.name",
            r"C:\Program Files\App\",
            r"D:\O'Brien\file.txt",
            r#"a\\"b"#,
            "two\u{2003}words",
            "",
        ]
        .map(str::to_owned);
        assert_eq!(split_args_line(&join_args_line(&args)), args);
    }

    #[test]
    fn builds_argument_lists_and_per_path_launches() {
        let ctx = MenuContext::sample_multi_select();
        let action = |for_each| ItemAction::Launch {
            program: "code.exe".into(),
            args: vec![
                "--reuse-window".into(),
                "@sel.paths".into(),
                "--count=@sel.count".into(),
            ],
            working_dir: Some("@sel.dir".into()),
            admin: true,
            hidden: true,
            for_each,
        };
        let plans = build_command_plan(&action(false), &ctx, None).unwrap();
        assert_eq!(plans[0].args[1..3], ctx.paths);
        assert_eq!(plans[0].args[3], "--count=2");
        assert_eq!(plans[0].working_dir, ctx.directory);
        assert!(plans[0].admin && plans[0].hidden);
        let mut launched = Vec::new();
        let outcome = execute_custom_action_with(&action(true), &ctx, None, |plan| {
            launched.push(plan.clone());
            Ok::<_, ExecutionError>(())
        })
        .unwrap();
        assert_eq!(outcome, ExecutionOutcome::Launched("code.exe".into()));
        assert_eq!(launched.len(), 2);
        assert_eq!(
            launched[1].args,
            ["--reuse-window", &ctx.paths[1], "--count=1"]
        );
    }

    #[test]
    fn shell_command_plans_inject_safe_environment_for_untrusted_names() {
        let hostile = r#"C:\Work\a & | ; $() ` %PATH% !X! 'quote'.txt"#;
        let second = r#"D:\Other\b"&|;%TEMP%!.md"#;
        let dir = r#"C:\Work\A&B|C;$(D) `E` "F" %PATH% !Z!"#;
        let ctx = MenuContext {
            paths: vec![hostile.into(), second.into()],
            directory: Some(dir.into()),
            ..MenuContext::default()
        };
        let action = ItemAction::ShellCommand {
            script: "Write-Output @sel.path_ps".into(),
            shell: ShellKind::PowerShell,
            keep_open: false,
            admin: false,
        };
        let plan = &build_command_plan(&action, &ctx, None).unwrap()[0];
        assert_eq!(plan.working_dir.as_deref(), Some(dir));
        assert_eq!(
            plan.env(),
            [
                ("AREM_SEL_PATH".to_owned(), hostile.to_owned()),
                ("AREM_SEL_DIR".to_owned(), dir.to_owned()),
                (
                    "AREM_SEL_NAME".to_owned(),
                    r#"a & | ; $() ` %PATH% !X! 'quote'.txt"#.to_owned()
                ),
                (
                    "AREM_SEL_STEM".to_owned(),
                    r#"a & | ; $() ` %PATH% !X! 'quote'"#.to_owned()
                ),
                ("AREM_SEL_EXT".to_owned(), "txt".to_owned()),
                ("AREM_SEL_COUNT".to_owned(), "2".to_owned()),
                ("AREM_SEL_PATHS".to_owned(), format!("{hostile}\n{second}")),
            ]
        );

        let cmd_action = ItemAction::ShellCommand {
            script: "echo @sel.path_cmd".into(),
            shell: ShellKind::Cmd,
            keep_open: false,
            admin: false,
        };
        let cmd_plan = &build_command_plan(&cmd_action, &ctx, None).unwrap()[0];
        assert_eq!(cmd_plan.program, "cmd.exe");
        assert_eq!(cmd_plan.env(), plan.env());

        let single = MenuContext {
            paths: vec![r"C:\Work\one.txt".into()],
            ..MenuContext::default()
        };
        let single_plan = &build_command_plan(&action, &single, None).unwrap()[0];
        assert_eq!(
            single_plan.env(),
            [
                ("AREM_SEL_PATH".to_owned(), r"C:\Work\one.txt".to_owned()),
                ("AREM_SEL_DIR".to_owned(), r"C:\Work".to_owned()),
                ("AREM_SEL_NAME".to_owned(), "one.txt".to_owned()),
                ("AREM_SEL_STEM".to_owned(), "one".to_owned()),
                ("AREM_SEL_EXT".to_owned(), "txt".to_owned()),
                ("AREM_SEL_COUNT".to_owned(), "1".to_owned()),
            ]
        );
        assert!(
            single_plan
                .env()
                .iter()
                .all(|(key, _)| key != "AREM_SEL_PATHS")
        );

        let launch = ItemAction::Launch {
            program: "tool.exe".into(),
            args: vec!["@sel.path".into()],
            working_dir: None,
            admin: false,
            hidden: false,
            for_each: false,
        };
        let launch_plan = &build_command_plan(&launch, &ctx, None).unwrap()[0];
        assert!(launch_plan.env().is_empty());
    }

    #[test]
    fn background_launch_has_a_location_but_no_selection_arguments() {
        let mut ctx = MenuContext::sample_background();
        ctx.directory = Some(r"\\host\Team Files\项目 A".into());
        let launch = ItemAction::Launch {
            program: "tool.exe".into(),
            args: vec!["@sel.paths".into(), "@sel.root".into(), "@sel.count".into()],
            working_dir: Some("@sel.dir".into()),
            admin: false,
            hidden: false,
            for_each: true,
        };
        let plans = build_command_plan(&launch, &ctx, None).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].working_dir, ctx.directory);
        assert_eq!(plans[0].args, [r"\\host\Team Files", "0"]);
    }

    #[test]
    fn root_arguments_round_trip_and_each_launch_uses_its_own_directory() {
        let ctx = MenuContext {
            paths: vec![
                r"\\host\Team Files\".into(),
                r"D:\".into(),
                r"\\?\UNC\主机\共享\子目录\项 1".into(),
            ],
            ..MenuContext::default()
        };
        let launch = |for_each| ItemAction::Launch {
            program: "tool.exe".into(),
            args: vec!["@sel.paths".into(), "--root=@sel.root".into()],
            working_dir: Some("@sel.dir".into()),
            admin: false,
            hidden: false,
            for_each,
        };
        let plans = build_command_plan(&launch(false), &ctx, None).unwrap();
        assert_eq!(plans[0].working_dir, None);
        assert_eq!(plans[0].args[..3], ctx.paths);
        assert_eq!(
            split_args_line(&plans[0].windows_parameters()),
            plans[0].args
        );

        let ctx = MenuContext {
            directory: Some(r"C:\search".into()),
            ..ctx
        };
        let plans = build_command_plan(&launch(true), &ctx, None).unwrap();
        assert_eq!(plans.len(), 3);
        for (index, (root, dir)) in [
            (r"\\host\Team Files", r"\\host\Team Files"),
            (r"D:\", r"D:\"),
            (r"\\?\UNC\主机\共享", r"\\?\UNC\主机\共享\子目录"),
        ]
        .into_iter()
        .enumerate()
        {
            let plan = &plans[index];
            assert_eq!(plan.working_dir.as_deref(), Some(dir));
            assert_eq!(
                plan.args,
                [ctx.paths[index].clone(), format!("--root={root}")]
            );
            assert_eq!(split_args_line(&plan.windows_parameters()), plan.args);
        }
    }

    #[test]
    fn preserves_shell_scripts_and_quotes_native_parameters() {
        let plan = shell_plan(
            r#"echo "C:\Some Path" & echo hello"#.into(),
            ShellKind::Cmd,
            true,
            false,
            None,
        );
        assert_eq!(
            plan.windows_parameters(),
            r#"/D /S /K "echo "C:\Some Path" & echo hello""#
        );
        assert_eq!(
            quote_windows_argument(r"C:\Some Path\", false),
            r#""C:\Some Path\\""#
        );
        assert_eq!(quote_windows_argument(r#"a"b"#, false), r#""a\"b""#);
        assert_eq!(quote_windows_argument("", false), "\"\"");
        assert_eq!(quote_windows_argument("a", true), "\"a\"");
        assert_eq!(encode_powershell("é"), "6QA=");
        let plan = shell_plan(
            "echo hi".into(),
            ShellKind::WindowsTerminal,
            true,
            true,
            Some(r"C:\work".into()),
        );
        assert_eq!(plan.program, "wt.exe");
        assert!(plan.admin);
        assert_eq!(
            plan.args,
            [
                "new-tab",
                "-d",
                r"C:\work",
                "powershell.exe",
                "-NoLogo",
                "-NoProfile",
                "-NoExit",
                "-EncodedCommand",
                "ZQBjAGgAbwAgAGgAaQA="
            ]
        );
    }

    #[test]
    fn returns_copy_and_builtin_requests_without_spawning() {
        let ctx = MenuContext::sample_multi_select();
        for command in [
            BuiltinCommand::ChangeExtension,
            BuiltinCommand::AddFilePrefix,
            BuiltinCommand::AddFileSuffix,
            BuiltinCommand::ReplaceFileText,
            BuiltinCommand::NumberFiles,
            BuiltinCommand::CopyToFolder,
            BuiltinCommand::MoveToFolder,
            BuiltinCommand::OpenShortcutLocation,
            BuiltinCommand::FileSha256,
            BuiltinCommand::SelectAll,
            BuiltinCommand::SelectNone,
            BuiltinCommand::InvertSelection,
        ] {
            assert_eq!(
                execute_custom_action(&ItemAction::Builtin { command }, &ctx, None).unwrap(),
                ExecutionOutcome::BuiltinRequested(command)
            );
        }
        let copy = ItemAction::Builtin {
            command: BuiltinCommand::CopyFileNames,
        };
        assert_eq!(
            execute_custom_action(&copy, &ctx, None).unwrap(),
            ExecutionOutcome::CopyRequested("main.rs\nCargo.toml".into())
        );
        let reload = ItemAction::Builtin {
            command: BuiltinCommand::ReloadConfig,
        };
        assert_eq!(
            execute_custom_action(&reload, &ctx, None).unwrap(),
            ExecutionOutcome::BuiltinRequested(BuiltinCommand::ReloadConfig)
        );
    }
}
