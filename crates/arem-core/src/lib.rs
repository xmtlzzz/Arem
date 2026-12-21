//! Arem core: Nilesoft-inspired context menu rules, evaluation, IPC protocol, and execution.

pub mod config;
pub mod context;
pub mod create;
pub mod eval;
pub mod exec;
pub mod ipc;
pub mod menu;
pub mod nss;
pub mod presets;

pub use config::*;
pub use context::{
    IconCaptureStats, MenuCaptureStats, MenuContext, MenuIconData, NativeMenuItem, VirtualContext,
    VirtualFolder, strip_mnemonic,
};
pub use eval::{
    EvalError, ProbeReason, ProbeTrace, WhereExplanation, eval_where, expand_template,
    explain_where, matches_condition,
};
pub use exec::{
    CommandPlan, ExecutionError, ExecutionOutcome, build_command_plan, execute_custom_action,
    execute_custom_action_with, join_args_line, launch_command, split_args_line,
};
pub use ipc::{
    COMPAT_PIPE_NAME, IpcRequest, IpcResponse, MAX_IPC_FRAME_BYTES, PIPE_NAME, read_frame,
    write_frame,
};
pub use menu::{
    BUILTIN_ICON_KEYS, IconSkipManifest, IconSourceKind, MenuActionBinding, MenuActionRow,
    MenuCommandRef, MenuEngine, MenuIconRef, MenuQuickButton, MenuSubMenuRow, MenuView,
    MenuViewItem, NativeRuleExplanation, ResolvedAction, ResolvedEntry, ResolvedMenu,
    ResolvedOrigin, ResolvedQuickAction, ResolvedSubMenu, RuleLookupTrace, RuleMatchMode,
    RuleMatchOutcome, RuleMissReason, explain_native_rules, is_builtin_icon_key,
    validate_native_find,
};
pub use nss::{NssConversion, NssConvertError, NssWarning, convert_nss_to_toml};
pub use presets::{default_nilesoft_config, default_nilesoft_config_for, localize_builtin_items};
