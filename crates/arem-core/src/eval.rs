//! Template interpolation and a bounded, typed predicate language.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::path::Path;

use thiserror::Error;

use crate::config::{MatchCondition, SelectionMode, TargetKind};
use crate::context::MenuContext;
use crate::exec::quote_windows_argument;
use metadata::{FileFacts, SelectionSnapshot};

#[cfg(test)]
mod expression_tests;
mod functions;
mod metadata;
mod paths;
mod patterns;
pub use metadata::{
    MAX_AGGREGATE_PROBES, ProbeOutcome, ProbeReason, ProbeTrace, probe_with_timeout,
};
pub use paths::{common_directory, drive_root, unc_root};
use paths::{directory_lines, file_uri, locations, selected_parent, selected_root};
pub(crate) use paths::{file_name, path_directory, selected_directory};

/// A single menu resolution or command plan. Never share a snapshot across clicks.
pub struct Evaluation<'a> {
    pub(crate) ctx: &'a MenuContext,
    /// Extended read-only disk predicates. Disabled means zero disk I/O.
    file_predicates: Cell<bool>,
    metadata: OnceCell<ProbeOutcome>,
    selection: OnceCell<SelectionSnapshot>,
    facts: RefCell<HashMap<String, FileFacts>>,
    dir_empty: RefCell<HashMap<String, (Option<bool>, ProbeReason)>>,
    probes: RefCell<Vec<ProbeTrace>>,
    now: OnceCell<i64>,
}

impl<'a> Evaluation<'a> {
    /// Evaluation with the default behavior: extended file predicates enabled.
    pub fn new(ctx: &'a MenuContext) -> Self {
        Self::with_file_predicates(ctx, true)
    }

    /// Evaluation that can short-circuit every extended disk probe.
    pub fn with_file_predicates(ctx: &'a MenuContext, enabled: bool) -> Self {
        Self {
            ctx,
            file_predicates: Cell::new(enabled),
            metadata: OnceCell::new(),
            selection: OnceCell::new(),
            facts: RefCell::new(HashMap::new()),
            dir_empty: RefCell::new(HashMap::new()),
            probes: RefCell::new(Vec::new()),
            now: OnceCell::new(),
        }
    }

    /// Whether extended read-only file and directory predicates may touch disk.
    pub fn file_predicates(&self) -> bool {
        self.file_predicates.get()
    }

    /// Menu resolution always follows the behavior snapshot it is given. Call
    /// this before the first probe; cached outcomes keep their original policy.
    pub(crate) fn set_file_predicates(&self, enabled: bool) {
        self.file_predicates.set(enabled);
    }

    pub(crate) fn record_probe(&self, path: &str, reason: ProbeReason) {
        self.probes.borrow_mut().push(ProbeTrace {
            path: path.to_owned(),
            reason,
        });
    }

    /// Explained probes recorded by this evaluation, in evaluation order.
    pub fn probe_traces(&self) -> Vec<ProbeTrace> {
        self.probes.borrow().clone()
    }

    /// Check multiple rules against the same time and file metadata snapshot.
    pub fn matches_condition(&self, cond: &MatchCondition) -> bool {
        matches_selection(cond, self.ctx) && self.expression_matches(cond).unwrap_or(false)
    }

    fn expression_matches(&self, cond: &MatchCondition) -> Result<bool, EvalError> {
        match cond.where_expr.as_deref() {
            Some(expr) if !expr.trim().is_empty() => {
                self.evaluate(expr)?.boolean(0).map(|v| v.unwrap_or(false))
            }
            _ => Ok(true),
        }
    }

    pub fn expand_template(&self, template: &str, clipboard: Option<&str>) -> String {
        expand(template, self, clipboard)
    }
}

/// Expands each variable once. Unknown variables are left intact for editing in the studio.
/// `@sel.paths` is a Windows-quoted argument list, and `@sel.paths_lines` uses newlines.
/// `@sel.path_ps`/`@sel.dir_ps`/`@sel.paths_ps` are PowerShell single-quoted literals, while
/// `@sel.path_cmd`/`@sel.dir_cmd` are cmd.exe-safe literals for untrusted paths.
/// `@sel.root` uses the first selection's drive or share root, or the background folder's.
/// `@sel.parent` follows that same item, independently of Explorer's `@sel.dir`.
/// Apart from the distinct folders in `@sel.dirs_lines`, line templates keep one line
/// per selected path, including empty lines for unsupported URIs or missing extensions.
pub fn expand_template(template: &str, ctx: &MenuContext, clipboard: Option<&str>) -> String {
    Evaluation::new(ctx).expand_template(template, clipboard)
}

fn expand(template: &str, evaluation: &Evaluation<'_>, clipboard: Option<&str>) -> String {
    let ctx = evaluation.ctx;
    let mut output = String::with_capacity(template.len());
    let mut rest = template;
    while let Some((before, variable)) = rest.split_once('@') {
        output.push_str(before);
        if let Some(input) = variable.strip_prefix("expr(") {
            let Some((expression, after)) = functions::split_expression(input) else {
                output.push('@');
                output.push_str(variable);
                return output;
            };
            match evaluation.evaluate(expression) {
                Ok(value) => value.append_to(&mut output),
                Err(_) => {
                    output.push('@');
                    output.push_str(&variable[..variable.len() - after.len()]);
                }
            }
            rest = after;
            continue;
        }
        let (prefix, tail) = variable.split_at(identifier_len(variable));
        let end = if let Some(name) = tail.strip_prefix('.')
            && matches!(
                prefix,
                "sel" | "env" | "time" | "sys" | "process" | "window"
            ) {
            prefix.len() + 1 + identifier_len(name)
        } else {
            prefix.len()
        };
        let (name, after) = variable.split_at(end);
        match name {
            "sel.path" => output.push_str(selected_path(ctx)),
            "sel.paths" => output.push_str(
                &ctx.paths
                    .iter()
                    .map(|path| quote_windows_argument(path, true))
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            "sel.path_ps" => output.push_str(&quote_powershell_literal(selected_path(ctx))),
            "sel.paths_ps" => output.push_str(
                &ctx.paths
                    .iter()
                    .map(|path| quote_powershell_literal(path))
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            "sel.path_cmd" => output.push_str(&quote_cmd_literal(selected_path(ctx))),
            "sel.paths_lines" => output.push_str(&ctx.paths.join("\n")),
            "sel.dirs_lines" => output.push_str(&directory_lines(ctx)),
            "sel.names_lines" | "sel.stems_lines" | "sel.posix_lines" | "sel.exts_lines"
            | "sel.uris_lines" | "sel.markdown_lines" => {
                for (index, path) in ctx.paths.iter().enumerate() {
                    if index > 0 {
                        output.push('\n');
                    }
                    match name {
                        "sel.names_lines" => output.push_str(file_name(path)),
                        "sel.stems_lines" => output.push_str(stem(path)),
                        "sel.exts_lines" => output.push_str(extension(path)),
                        "sel.uris_lines" => output.push_str(&file_uri(path)),
                        "sel.markdown_lines" => push_markdown_link(&mut output, path),
                        _ => output.push_str(&path.replace('\\', "/")),
                    }
                }
            }
            "sel.posix" => output.push_str(&selected_path(ctx).replace('\\', "/")),
            "sel.dir" => output.push_str(selected_directory(ctx)),
            "sel.dir_ps" => output.push_str(&quote_powershell_literal(selected_directory(ctx))),
            "sel.dir_cmd" => output.push_str(&quote_cmd_literal(selected_directory(ctx))),
            "sel.parent" => output.push_str(selected_parent(ctx)),
            "sel.uri" => output.push_str(&file_uri(selected_path(ctx))),
            "sel.root" => output.push_str(selected_root(ctx)),
            "sel.name" => output.push_str(file_name(selected_path(ctx))),
            "sel.stem" => output.push_str(stem(selected_path(ctx))),
            "sel.ext" => output.push_str(extension(selected_path(ctx))),
            "sel.count" => output.push_str(&ctx.selection_count().to_string()),
            "clipboard" => output.push_str(clipboard.unwrap_or_default()),
            name if name.starts_with("env.") && name.len() > 4 => {
                output.push_str(&std::env::var(&name[4..]).unwrap_or_default());
            }
            _ => {
                if let Some(value) = evaluation.property(name, true) {
                    value.append_to(&mut output);
                } else {
                    output.push('@');
                    output.push_str(name);
                }
            }
        }
        rest = after;
    }
    output.push_str(rest);
    output
}

fn identifier_len(text: &str) -> usize {
    text.bytes()
        .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == b'_')
        .count()
}

fn selected_path(ctx: &MenuContext) -> &str {
    ctx.paths.first().map_or("", String::as_str)
}

fn quote_powershell_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn quote_cmd_literal(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for ch in value.chars() {
        match ch {
            // Doubling keeps the quote parity stable, so later metacharacters stay quoted.
            '"' => quoted.push_str("\"\""),
            // cmd expands %NAME% even inside quotes; end the quoted segment and emit a
            // caret-escaped percent so no expansion or pairing can occur.
            '%' => quoted.push_str("\"^%\""),
            // Caret prevents delayed !NAME! expansion when /V:ON is active.
            '!' => quoted.push_str("^!"),
            // Never emit raw line breaks or NULs that could split a cmd.exe line.
            '\r' | '\n' | '\0' => {}
            _ => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}

fn push_markdown_link(output: &mut String, path: &str) {
    let uri = file_uri(path);
    if uri.is_empty() {
        return;
    }
    let name = file_name(path);
    let label = if name.is_empty() { path } else { name };
    output.push('[');
    for ch in label.chars() {
        if matches!(ch, '\\' | '[' | ']' | '*' | '_' | '`' | '&' | '~') {
            output.push('\\');
        }
        output.push(ch);
    }
    output.push_str("](");
    output.push_str(&uri);
    output.push(')');
}

pub(crate) fn stem(path: &str) -> &str {
    Path::new(file_name(path))
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
}

pub(crate) fn extension(path: &str) -> &str {
    Path::new(file_name(path))
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
}

fn has_target(ctx: &MenuContext, kind: TargetKind) -> bool {
    kind == TargetKind::Any
        || (kind == TargetKind::Virtual && ctx.is_virtual())
        || (kind == TargetKind::Multiple && ctx.selection_count() > 1)
        || ctx.targets.contains(&kind)
}

/// Every selected target is of `kind`; `Multiple` is a flag, not a kind.
fn selection_all(ctx: &MenuContext, kind: TargetKind) -> bool {
    ctx.targets.contains(&kind)
        && ctx
            .targets
            .iter()
            .all(|target| *target == kind || *target == TargetKind::Multiple)
}

/// Selection-shape properties with zero disk I/O. `has_*` reports any selected
/// target of that kind, while `all_*` (and `sel.is_file`/`sel.is_dir`) require
/// every selected target to be of that kind.
fn pure_selection_property(ctx: &MenuContext, name: &str) -> Option<Value> {
    let value = match name {
        "sel.is_file" | "sel.all_files" => selection_all(ctx, TargetKind::File),
        "sel.is_dir" | "sel.all_dirs" => selection_all(ctx, TargetKind::Directory),
        "sel.has_files" => has_target(ctx, TargetKind::File),
        "sel.has_dirs" => has_target(ctx, TargetKind::Directory),
        "sel.all_local" => locations(ctx).all(|path| drive_root(path).is_some()),
        "sel.any_unc" => locations(ctx).any(|path| unc_root(path).is_some()),
        "sel.all_same_dir" => common_directory(&ctx.paths).is_some(),
        _ => return None,
    };
    Some(Value::Bool(value))
}

fn same_extension(ctx: &MenuContext) -> bool {
    if ctx.paths.len() < 2
        || !ctx.targets.contains(&TargetKind::File)
        || ctx
            .targets
            .iter()
            .any(|target| !matches!(target, TargetKind::File | TargetKind::Multiple))
    {
        return false;
    }
    let first = extension(&ctx.paths[0]).to_lowercase();
    !first.is_empty()
        && ctx.paths[1..]
            .iter()
            .all(|path| extension(path).to_lowercase() == first)
}

pub fn matches_condition(cond: &MatchCondition, ctx: &MenuContext) -> bool {
    Evaluation::new(ctx).matches_condition(cond)
}

/// Studio needs expression errors even when the current selection does not match.
pub fn preview_condition(cond: &MatchCondition, ctx: &MenuContext) -> Result<bool, EvalError> {
    Ok(Evaluation::new(ctx).expression_matches(cond)? && matches_selection(cond, ctx))
}

fn matches_selection(cond: &MatchCondition, ctx: &MenuContext) -> bool {
    if !cond.targets.is_empty() && !cond.targets.iter().any(|kind| has_target(ctx, *kind)) {
        return false;
    }
    let selection_matches = match cond.selection {
        SelectionMode::Any => true,
        SelectionMode::Single => {
            ctx.selection_count() == 1 && !has_target(ctx, TargetKind::Multiple)
        }
        SelectionMode::Multiple => has_target(ctx, TargetKind::Multiple),
        SelectionMode::SameExtension => same_extension(ctx),
    };
    if !selection_matches {
        return false;
    }
    if !cond.extensions.is_empty()
        && (ctx.paths.is_empty()
            || !ctx.paths.iter().all(|path| {
                let actual = extension(path).to_lowercase();
                cond.extensions
                    .iter()
                    .any(|wanted| actual == wanted.trim().trim_start_matches('.').to_lowercase())
            }))
    {
        return false;
    }
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("{message} at byte {offset}")]
pub struct EvalError {
    pub offset: usize,
    pub message: String,
}

impl EvalError {
    fn new(offset: usize, message: impl Into<String>) -> Self {
        Self {
            offset,
            message: message.into(),
        }
    }
}

/// Result of evaluating one `where` expression with its disk-probe trail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhereExplanation {
    /// Boolean result, or `None` when the expression produced a missing value.
    pub result: Option<bool>,
    /// Parse, type or evaluation error, if any.
    pub error: Option<EvalError>,
    /// Every probe that ran, in evaluation order.
    pub probes: Vec<ProbeTrace>,
}

/// Evaluate `expr` once, keeping the probe trail even when it fails.
/// Short-circuited branches never probe, exactly like menu resolution.
pub fn explain_where(expr: &str, ctx: &MenuContext, file_predicates: bool) -> WhereExplanation {
    let evaluation = Evaluation::with_file_predicates(ctx, file_predicates);
    let (result, error) = match evaluation.evaluate(expr).and_then(|value| value.boolean(0)) {
        Ok(result) => (result, None),
        Err(error) => (None, Some(error)),
    };
    WhereExplanation {
        result,
        error,
        probes: evaluation.probe_traces(),
    }
}

/// Returns a boolean, with `!`, comparison, `&&`, and `||` in descending precedence.
/// Both sides of a logical operator are validated. String comparisons are case-sensitive.
/// sel.is_unc requires all selected paths to be UNC, while sel.has_unc accepts any.
/// Both test the current folder on background clicks and never resolve mapped drives.
pub fn eval_where(expr: &str, ctx: &MenuContext) -> Result<bool, EvalError> {
    Ok(Evaluation::new(ctx)
        .evaluate(expr)?
        .boolean(0)?
        .unwrap_or(false))
}

impl Evaluation<'_> {
    fn host_property(&self, name: &str) -> Option<Value> {
        let text = match name {
            "sys.os" => std::env::consts::OS,
            "sys.arch" => std::env::consts::ARCH,
            "sys.is_64bit" => return Some(Value::Bool(cfg!(target_pointer_width = "64"))),
            "process.name" => file_name(&self.ctx.source_process),
            "window.class" => &self.ctx.window_class,
            _ => return None,
        };
        Some(if text.is_empty() {
            Value::Missing(Kind::Text)
        } else {
            Value::Text(text.to_owned())
        })
    }

    fn evaluate(&self, expr: &str) -> Result<Value, EvalError> {
        let mut lexer = Lexer {
            input: expr,
            offset: 0,
        };
        let next = lexer.next()?;
        let mut parser = Parser {
            lexer,
            next,
            evaluation: self,
            active: true,
        };
        let result = parser.parse_or(0)?;
        if parser.next.kind != Token::End {
            return Err(EvalError::new(parser.next.offset, "unexpected token"));
        }
        Ok(result)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Text,
    Integer,
    Bool,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Value {
    Text(String),
    Integer(i64),
    Bool(bool),
    Missing(Kind),
}

impl Value {
    fn kind(&self) -> Kind {
        match self {
            Self::Text(_) => Kind::Text,
            Self::Integer(_) => Kind::Integer,
            Self::Bool(_) => Kind::Bool,
            Self::Missing(kind) => *kind,
        }
    }

    fn append_to(self, output: &mut String) {
        match self {
            Self::Text(s) => output.push_str(&s),
            Self::Integer(i) => output.push_str(&i.to_string()),
            Self::Bool(b) => output.push_str(if b { "true" } else { "false" }),
            Self::Missing(_) => {}
        }
    }

    fn boolean(self, offset: usize) -> Result<Option<bool>, EvalError> {
        match self {
            Self::Bool(value) => Ok(Some(value)),
            Self::Missing(Kind::Bool) => Ok(None),
            _ => Err(EvalError::new(offset, "expected a boolean")),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    Literal(Value),
    Identifier(&'a str),
    End,
    Open,
    Close,
    Comma,
    Or,
    And,
    Not,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Contains,
    StartsWith,
    EndsWith,
}

struct Spanned<'a> {
    kind: Token<'a>,
    offset: usize,
}

struct Lexer<'a> {
    input: &'a str,
    offset: usize,
}

impl<'a> Lexer<'a> {
    fn next(&mut self) -> Result<Spanned<'a>, EvalError> {
        let rest = self.input[self.offset..].trim_start();
        let offset = self.input.len() - rest.len();
        let Some(first) = rest.chars().next() else {
            return Ok(Spanned {
                kind: Token::End,
                offset,
            });
        };
        for (operator, kind) in [
            ("||", Token::Or),
            ("&&", Token::And),
            ("==", Token::Equal),
            ("!=", Token::NotEqual),
            ("<=", Token::LessEqual),
            (">=", Token::GreaterEqual),
            ("!", Token::Not),
            ("<", Token::Less),
            (">", Token::Greater),
            ("(", Token::Open),
            (")", Token::Close),
            (",", Token::Comma),
        ] {
            if rest.starts_with(operator) {
                self.offset = offset + operator.len();
                return Ok(Spanned { kind, offset });
            }
        }
        let (kind, len) = match first {
            '\'' | '"' => {
                let (text, len) = lex_string(rest, offset, first)?;
                (Token::Literal(Value::Text(text)), len)
            }
            '0'..='9' | '-' | '+' => {
                let sign = usize::from(first == '-' || first == '+');
                let len = sign + rest[sign..].bytes().take_while(u8::is_ascii_digit).count();
                let number = rest[..len]
                    .parse()
                    .map_err(|_| EvalError::new(offset, "invalid integer"))?;
                (Token::Literal(Value::Integer(number)), len)
            }
            'a'..='z' | 'A'..='Z' | '_' => {
                let len = rest
                    .bytes()
                    .take_while(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'.'))
                    .count();
                let word = &rest[..len];
                let kind = match word {
                    "true" => Token::Literal(Value::Bool(true)),
                    "false" => Token::Literal(Value::Bool(false)),
                    "contains" => Token::Contains,
                    "starts_with" => Token::StartsWith,
                    "ends_with" => Token::EndsWith,
                    _ => Token::Identifier(word),
                };
                (kind, len)
            }
            _ => {
                return Err(EvalError::new(
                    offset,
                    format!("unexpected character {first:?}"),
                ));
            }
        };
        self.offset = offset + len;
        Ok(Spanned { kind, offset })
    }
}

fn lex_string(input: &str, offset: usize, quote: char) -> Result<(String, usize), EvalError> {
    let mut chars = input.char_indices().skip(1);
    let mut string = String::new();
    while let Some((index, ch)) = chars.next() {
        match ch {
            ch if ch == quote => return Ok((string, index + 1)),
            '\\' => {
                let ch = match chars.next() {
                    Some((_, ch @ ('\\' | '"' | '\''))) => ch,
                    Some((_, 'n')) => '\n',
                    Some((_, 'r')) => '\r',
                    Some((_, 't')) => '\t',
                    _ => return Err(EvalError::new(offset + index, "invalid string escape")),
                };
                string.push(ch);
            }
            _ => string.push(ch),
        }
    }
    Err(EvalError::new(offset, "unterminated string"))
}

const MAX_NESTING: usize = 64;

struct Parser<'a, 'ctx> {
    lexer: Lexer<'a>,
    next: Spanned<'a>,
    evaluation: &'ctx Evaluation<'ctx>,
    // Parse and type-check skipped branches, but never query the filesystem there.
    active: bool,
}

impl<'a> Parser<'a, '_> {
    fn advance(&mut self) -> Result<Spanned<'a>, EvalError> {
        Ok(std::mem::replace(&mut self.next, self.lexer.next()?))
    }

    fn parse_or(&mut self, depth: usize) -> Result<Value, EvalError> {
        let mut left = self.parse_and(depth)?;
        while self.next.kind == Token::Or {
            let op = self.advance()?;
            let first = left.boolean(op.offset)?;
            let active = self.active;
            self.active &= first != Some(true);
            let second = self.parse_and(depth)?.boolean(op.offset)?;
            self.active = active;
            left = match (first, second) {
                (Some(true), _) | (_, Some(true)) => Value::Bool(true),
                (Some(false), Some(false)) => Value::Bool(false),
                _ => Value::Missing(Kind::Bool),
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self, depth: usize) -> Result<Value, EvalError> {
        let mut left = self.parse_comparison(depth)?;
        while self.next.kind == Token::And {
            let op = self.advance()?;
            let first = left.boolean(op.offset)?;
            let active = self.active;
            self.active &= first != Some(false);
            let second = self.parse_comparison(depth)?.boolean(op.offset)?;
            self.active = active;
            left = match (first, second) {
                (Some(false), _) | (_, Some(false)) => Value::Bool(false),
                (Some(true), Some(true)) => Value::Bool(true),
                _ => Value::Missing(Kind::Bool),
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self, depth: usize) -> Result<Value, EvalError> {
        let left = self.parse_unary(depth)?;
        if !matches!(
            self.next.kind,
            Token::Equal
                | Token::NotEqual
                | Token::Less
                | Token::LessEqual
                | Token::Greater
                | Token::GreaterEqual
                | Token::Contains
                | Token::StartsWith
                | Token::EndsWith
        ) {
            return Ok(left);
        }
        let op = self.advance()?;
        let right = self.parse_unary(depth)?;
        compare(left, right, op)
    }

    fn parse_unary(&mut self, depth: usize) -> Result<Value, EvalError> {
        if depth > MAX_NESTING {
            return Err(EvalError::new(
                self.next.offset,
                "expression nesting limit exceeded",
            ));
        }
        let next = self.advance()?;
        match next.kind {
            Token::Not => Ok(self
                .parse_unary(depth + 1)?
                .boolean(next.offset)?
                .map_or(Value::Missing(Kind::Bool), |value| Value::Bool(!value))),
            Token::Open => {
                let value = self.parse_or(depth + 1)?;
                if self.next.kind != Token::Close {
                    return Err(EvalError::new(self.next.offset, "expected ')'"));
                }
                self.advance()?;
                Ok(value)
            }
            Token::Literal(value) => Ok(value),
            Token::Identifier(name) if self.next.kind == Token::Open => {
                self.call(name, next.offset, depth + 1)
            }
            Token::Contains => self.call("contains", next.offset, depth + 1),
            Token::StartsWith => self.call("starts_with", next.offset, depth + 1),
            Token::EndsWith => self.call("ends_with", next.offset, depth + 1),
            Token::Identifier(name) => self.resolve(name, next.offset),
            _ => Err(EvalError::new(next.offset, "expected a value")),
        }
    }

    fn resolve(&self, name: &str, offset: usize) -> Result<Value, EvalError> {
        let ctx = self.evaluation.ctx;
        let path = selected_path(ctx);
        let value = match name {
            "sel.ext" => Value::Text(extension(path).into()),
            "sel.stem" => Value::Text(stem(path).into()),
            "sel.has_ext" => Value::Bool(ctx.paths.iter().any(|p| !extension(p).is_empty())),
            "sel.name" => Value::Text(file_name(path).into()),
            "sel.path" => Value::Text(path.into()),
            "sel.dir" => Value::Text(selected_directory(ctx).into()),
            "sel.parent" => Value::Text(selected_parent(ctx).into()),
            "sel.root" => Value::Text(selected_root(ctx).into()),
            "sel.is_unc" => Value::Bool(locations(ctx).all(|path| unc_root(path).is_some())),
            "sel.has_unc" => Value::Bool(locations(ctx).any(|path| unc_root(path).is_some())),
            "sel.count" => Value::Integer(ctx.selection_count() as i64),
            "sel.is_back" => Value::Bool(has_target(ctx, TargetKind::Background)),
            "sel.is_desktop" => Value::Bool(has_target(ctx, TargetKind::Desktop)),
            "sel.is_taskbar" => Value::Bool(has_target(ctx, TargetKind::Taskbar)),
            "sel.is_drive" => Value::Bool(has_target(ctx, TargetKind::Drive)),
            "sel.is_multi" => Value::Bool(has_target(ctx, TargetKind::Multiple)),
            "sel.has_view" => Value::Bool(
                ctx.capture
                    .as_deref()
                    .is_some_and(|stats| stats.explorer_view != 0),
            ),
            "key.shift" => Value::Bool(ctx.shift_down),
            "key.ctrl" => Value::Bool(ctx.ctrl_down),
            "key.alt" => Value::Bool(ctx.alt_down),
            "key.win" => Value::Bool(ctx.win_down),
            _ => {
                return self
                    .evaluation
                    .property(name, self.active)
                    .ok_or_else(|| EvalError::new(offset, format!("unknown identifier {name:?}")));
            }
        };
        Ok(value)
    }
}

fn compare(left: Value, right: Value, op: Spanned<'_>) -> Result<Value, EvalError> {
    if left.kind() != right.kind() {
        return Err(EvalError::new(
            op.offset,
            "comparison operands must have the same type",
        ));
    }
    let ordering = left.kind() != Kind::Bool;
    let result = match op.kind {
        Token::Equal => left == right,
        Token::NotEqual => left != right,
        Token::Less if ordering => left < right,
        Token::LessEqual if ordering => left <= right,
        Token::Greater if ordering => left > right,
        Token::GreaterEqual if ordering => left >= right,
        Token::Contains | Token::StartsWith | Token::EndsWith if left.kind() == Kind::Text => {
            let (Value::Text(a), Value::Text(b)) = (&left, &right) else {
                return Ok(Value::Missing(Kind::Bool));
            };
            match op.kind {
                Token::Contains => a.contains(b),
                Token::StartsWith => a.starts_with(b),
                _ => a.ends_with(b),
            }
        }
        _ => {
            return Err(EvalError::new(
                op.offset,
                "operator is unsupported for these operands",
            ));
        }
    };
    if matches!(left, Value::Missing(_)) || matches!(right, Value::Missing(_)) {
        Ok(Value::Missing(Kind::Bool))
    } else {
        Ok(Value::Bool(result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_parents_are_independent_of_the_explorer_view() {
        let mut ctx = MenuContext {
            directory: Some(r"Z:\Search".into()),
            paths: vec![
                r"C:\Docs\.env".into(),
                r"\\host\share\file.TXT".into(),
                "c:/docs/archive.tar.gz".into(),
            ],
            ..Default::default()
        };
        assert_eq!(
            expand_template("@sel.dir|@sel.parent|@sel.dirs_lines", &ctx, None),
            "Z:\\Search|C:\\Docs|C:\\Docs\n\\\\host\\share"
        );
        assert_eq!(expand_template("@sel.exts_lines", &ctx, None), "\nTXT\ngz");
        assert_eq!(
            eval_where("sel.parent != sel.dir && sel.has_ext", &ctx),
            Ok(true)
        );
        ctx.paths.clear();
        assert_eq!(eval_where("sel.has_ext", &ctx), Ok(false));
        assert_eq!(
            expand_template(
                "@sel.parent|@sel.dirs_lines|@sel.uri|@sel.uris_lines|@sel.markdown_lines",
                &ctx,
                None
            ),
            r"Z:\||||"
        );
        ctx.directory = Some(r"\\host\share\".into());
        assert_eq!(expand_template("@sel.parent", &ctx, None), r"\\host\share");
    }

    #[test]
    fn file_links_encode_utf8_and_escape_markdown_without_probing_the_file_system() {
        let ctx = MenuContext {
            paths: vec![
                r"\\?\C:\图\a [1]#%.txt".into(),
                r"\\?\unc\s\dir\(@sel.name)".into(),
            ],
            ..Default::default()
        };
        let first = "file:///C:/%E5%9B%BE/a%20%5B1%5D%23%25.txt";
        let second = "file://s/dir/%28%40sel.name%29";
        assert_eq!(expand_template("@sel.uri", &ctx, None), first);
        assert_eq!(
            expand_template("@sel.uris_lines", &ctx, None),
            format!("{first}\n{second}")
        );
        assert_eq!(
            expand_template("@sel.markdown_lines", &ctx, None),
            format!("[a \\[1\\]#%.txt]({first})\n[(@sel.name)]({second})")
        );
        assert_eq!(file_uri("D:/"), "file:///D:/");
        assert_eq!(
            file_uri(r"\\srv\team files\x&y"),
            "file://srv/team%20files/x%26y"
        );
        for path in ["relative", r"C:file", r"\\host", r"\\.\pipe\name"] {
            assert!(file_uri(path).is_empty());
        }
    }

    #[test]
    fn selection_lines_preserve_order_unicode_and_literal_variables() {
        let ctx = MenuContext {
            paths: vec![
                r"C:\资料\a b.tar.gz".into(),
                r"\\host\docs\.env".into(),
                r"D:\@sel.name.txt".into(),
            ],
            ..Default::default()
        };
        assert_eq!(
            expand_template("@sel.names_lines", &ctx, None),
            "a b.tar.gz\n.env\n@sel.name.txt"
        );
        assert_eq!(
            expand_template("@sel.stems_lines", &ctx, None),
            "a b.tar\n.env\n@sel.name"
        );
        assert_eq!(
            expand_template("@sel.posix_lines", &ctx, None),
            "C:/资料/a b.tar.gz\n//host/docs/.env\nD:/@sel.name.txt"
        );
        assert_eq!(
            expand_template("@sel.names_lines", &MenuContext::default(), None),
            ""
        );
    }

    #[test]
    fn preview_reports_invalid_expressions_even_when_selection_does_not_match() {
        let cond = MatchCondition {
            selection: SelectionMode::SameExtension,
            where_expr: Some("sel.count >".into()),
            ..Default::default()
        };
        let ctx = MenuContext::default();
        assert!(preview_condition(&cond, &ctx).is_err());
        assert!(!matches_condition(&cond, &ctx));
    }

    #[test]
    fn same_extension_requires_multiple_files_with_a_nonempty_shared_suffix() {
        let condition = MatchCondition {
            selection: SelectionMode::SameExtension,
            ..Default::default()
        };
        let mut ctx = MenuContext {
            paths: vec!["a.TXT".into(), "b.v2.txt".into()],
            targets: vec![TargetKind::File, TargetKind::Multiple],
            ..Default::default()
        };
        assert!(matches_condition(&condition, &ctx));
        ctx.targets.push(TargetKind::Directory);
        assert!(!matches_condition(&condition, &ctx));
        ctx.targets.pop();
        ctx.paths[1] = "b.md".into();
        assert!(!matches_condition(&condition, &ctx));
        ctx.paths.pop();
        assert!(!matches_condition(&condition, &ctx));
        ctx.paths = vec![".env".into(), "LICENSE".into()];
        assert!(!matches_condition(&condition, &ctx));
    }

    #[test]
    fn expands_selection_clipboard_and_environment() {
        let ctx = MenuContext::sample_multi_select();
        let dir = ctx.directory.as_deref().unwrap();
        let [first, second] = ctx.paths.as_slice() else {
            panic!("expected two paths")
        };
        assert_eq!(
            expand_template(
                "@sel.path | @sel.dir | @sel.name | @sel.stem.bak | @sel.ext | @sel.count",
                &ctx,
                None
            ),
            format!("{first} | {dir} | main.rs | main.bak | rs | 2")
        );
        assert_eq!(
            expand_template("@sel.paths", &ctx, None),
            format!("\"{first}\" \"{second}\"")
        );
        assert_eq!(
            expand_template("@sel.paths_lines", &ctx, None),
            format!("{first}\n{second}")
        );
        assert_eq!(
            expand_template("@sel.posix", &ctx, None),
            first.replace('\\', "/")
        );
        assert_eq!(
            expand_template(
                "@clipboard / @sel.pathology / 名称@",
                &ctx,
                Some("@sel.name")
            ),
            "@sel.name / @sel.pathology / 名称@"
        );
        assert_eq!(
            expand_template("@env.PATH", &ctx, None),
            std::env::var("PATH").unwrap_or_default()
        );
    }

    #[test]
    fn powershell_quoted_templates_escape_single_quotes_and_keep_metacharacters_literal() {
        let ctx = MenuContext {
            paths: vec![
                r"C:\Work\evil & | ; $(calc) `tick` %PATH% !X! 'quote'.txt".into(),
                r"D:\O'Brien\$(dir) & file.ps1".into(),
            ],
            directory: Some(r#"C:\Work\A&B|C;D$(E) `F` "G" %PATH% !X! 'dir'"#.into()),
            ..MenuContext::default()
        };
        assert_eq!(
            expand_template("@sel.path_ps", &ctx, None),
            r"'C:\Work\evil & | ; $(calc) `tick` %PATH% !X! ''quote''.txt'"
        );
        assert_eq!(
            expand_template("@sel.dir_ps", &ctx, None),
            r#"'C:\Work\A&B|C;D$(E) `F` "G" %PATH% !X! ''dir'''"#
        );
        assert_eq!(
            expand_template("@sel.paths_ps", &ctx, None),
            r"'C:\Work\evil & | ; $(calc) `tick` %PATH% !X! ''quote''.txt' 'D:\O''Brien\$(dir) & file.ps1'"
        );

        let empty = MenuContext::default();
        assert_eq!(expand_template("@sel.path_ps", &empty, None), "''");
        assert_eq!(expand_template("@sel.dir_ps", &empty, None), "''");
        assert_eq!(expand_template("@sel.paths_ps", &empty, None), "");
    }

    #[test]
    fn cmd_quoted_templates_neutralize_metacharacters_expansion_and_quotes() {
        let hostile = r#"C:\Work\a & b | c ; d $(e) `f "q" %PATH% !X! 's.txt"#;
        let expected = r#""C:\Work\a & b | c ; d $(e) `f ""q"" "^%"PATH"^%" ^!X^! 's.txt""#;
        assert_eq!(quote_cmd_literal(hostile), expected);

        let dir = r#"C:\Work\A&B|C;D$(E) `F` "G" %TEMP% !Y! 'dir'"#;
        let expected_dir = r#""C:\Work\A&B|C;D$(E) `F` ""G"" "^%"TEMP"^%" ^!Y^! 'dir'""#;
        let ctx = MenuContext {
            paths: vec![hostile.into(), r"C:\Other\a&b|c.txt".into()],
            directory: Some(dir.into()),
            ..MenuContext::default()
        };
        assert_eq!(expand_template("@sel.path_cmd", &ctx, None), expected);
        assert_eq!(expand_template("@sel.dir_cmd", &ctx, None), expected_dir);
        assert_eq!(
            quote_cmd_literal(r#"C:\a%PATH%b!X!c"d&e|f;g$(h)"#),
            r#""C:\a"^%"PATH"^%"b^!X^!c""d&e|f;g$(h)""#
        );
    }

    #[test]
    fn handles_background_and_root_directory_paths() {
        let ctx = MenuContext::sample_background();
        assert_eq!(
            expand_template("@sel.path|@sel.count|@sel.dir", &ctx, None),
            format!("|0|{}", ctx.directory.unwrap())
        );
        let ctx = MenuContext {
            paths: vec![r"C:\.gitignore".into()],
            ..MenuContext::default()
        };
        assert_eq!(
            expand_template("@sel.dir|@sel.stem|@sel.ext", &ctx, None),
            r"C:\|.gitignore|"
        );
    }

    #[test]
    fn root_and_directory_do_not_traverse_above_drives_or_shares() {
        for (path, root, dir) in [
            (r"C:\", r"C:\", r"C:\"),
            ("D:/file.txt", "D:/", "D:/"),
            (r"\\?\C:\x", r"\\?\C:\", r"\\?\C:\"),
            (r"\\主机\共享", r"\\主机\共享", r"\\主机\共享"),
            (r"\\主机\共享\", r"\\主机\共享", r"\\主机\共享"),
            (r"\\主机\共享\file", r"\\主机\共享", r"\\主机\共享"),
            ("//host/share/sub/dir/", "//host/share", "//host/share/sub"),
            (r"\\?\UNC\srv\a b\", r"\\?\UNC\srv\a b", r"\\?\UNC\srv\a b"),
            (
                r"\\?\unc\s\共享\子\项",
                r"\\?\unc\s\共享",
                r"\\?\unc\s\共享\子",
            ),
            (r"\\server", "", ""),
            (r"\\?\UNC\server", "", ""),
            ("relative", "", ""),
        ] {
            let ctx = MenuContext {
                paths: vec![path.into()],
                ..MenuContext::default()
            };
            assert_eq!(
                expand_template("@sel.root|@sel.dir", &ctx, None),
                format!("{root}|{dir}"),
                "{path}"
            );
        }
    }

    #[test]
    fn unc_filters_distinguish_background_mixed_and_entirely_unc_selections() {
        let mut ctx = MenuContext {
            targets: vec![TargetKind::Background],
            directory: Some(r"\\server\Team Files\src".into()),
            ..MenuContext::default()
        };
        assert_eq!(
            eval_where(
                "sel.is_unc && sel.has_unc && sel.is_back && sel.count == 0",
                &ctx
            ),
            Ok(true)
        );
        assert_eq!(
            expand_template("@sel.path|@sel.root|@sel.dir", &ctx, None),
            r"|\\server\Team Files|\\server\Team Files\src"
        );
        ctx.targets = vec![TargetKind::File];
        ctx.paths = vec![
            r"\\server\Team Files\a.txt".into(),
            r"\\?\UNC\host\shared\b.txt".into(),
        ];
        ctx.directory = None;
        let condition = MatchCondition {
            selection: SelectionMode::Multiple,
            extensions: vec!["txt".into()],
            where_expr: Some(
                r"sel.is_unc && sel.has_unc && sel.root == '\\\\server\\Team Files'".into(),
            ),
            ..MatchCondition::default()
        };
        assert!(matches_condition(&condition, &ctx));
        assert_eq!(selected_directory(&ctx), "");
        ctx.paths[1] = r"Z:\b.txt".into();
        assert!(!matches_condition(&condition, &ctx));
        for _ in 0..2 {
            assert_eq!(eval_where("!sel.is_unc && sel.has_unc", &ctx), Ok(true));
            ctx.paths.reverse();
        }
        ctx.paths.remove(0);
        ctx.directory = Some(r"\\host\search".into());
        assert_eq!(eval_where("!sel.is_unc && !sel.has_unc", &ctx), Ok(true));
        assert_eq!(
            eval_where("sel.is_unc || sel.has_unc", &MenuContext::default()),
            Ok(false)
        );
    }

    #[test]
    fn unc_requires_a_server_and_share_and_excludes_local_device_paths() {
        for path in [
            r"\local",
            r"\\server",
            r"\\server\",
            r"\\server\\name",
            r"\\.\pipe\name",
            r"\\?\C:\dir",
            r"\\?\Volume{abcd}\",
            r"\\?\UNC\server",
            r"\\?\中文\dir",
            "https://host/share",
            "Z:/share",
        ] {
            assert_eq!(unc_root(path), None, "{path}");
        }
    }

    #[test]
    fn evaluates_precedence_and_comparisons() {
        let ctx = MenuContext::sample_shift_file();
        for expr in [
            "true || false && false",
            "!(false || false) && key.shift && !key.ctrl",
            "sel.count >= 1 && sel.count < +2 && sel.count > -2 && sel.count <= 1",
            "sel.ext == 'rs' && sel.name != 'lib.rs' && sel.is_file && !sel.is_drive",
            r#"sel.dir starts_with "C:\\" && sel.path contains 'Arem Studio' && sel.name ends_with '.rs'"#,
            r#"'a\'\n' == "a'\n" && 'abc' < 'abd' && false != true"#,
        ] {
            assert_eq!(eval_where(expr, &ctx), Ok(true), "{expr}");
        }
        assert_eq!(eval_where("(true || false) && false", &ctx), Ok(false));
        assert_eq!(
            eval_where(
                "sel.is_dir || key.alt || key.win || sel.is_back || sel.is_desktop || sel.is_multi",
                &ctx
            ),
            Ok(false)
        );
    }

    #[test]
    fn reports_malformed_and_mistyped_expressions() {
        let ctx = MenuContext::sample_file();
        for expr in [
            "",
            "key.missing",
            "true &&",
            "true || unknown",
            "(true",
            "true false",
            "sel.count == 'one'",
            "sel.count contains 1",
            "false < true",
            "sel.name",
            "'unterminated",
            r#"'a\z' == 'a'"#,
            "9223372036854775808 == 1",
            "true & true",
        ] {
            assert!(eval_where(expr, &ctx).is_err(), "{expr}");
        }
        assert!(eval_where(&format!("{}true", "!".repeat(MAX_NESTING + 10)), &ctx).is_err());
        assert!(eval_where(&format!("{}true{}", "(".repeat(100), ")".repeat(100)), &ctx).is_err());
    }

    #[test]
    fn condition_combines_targets_selection_extensions_and_expression() {
        let mut cond = MatchCondition {
            targets: vec![TargetKind::File],
            extensions: vec![".RS".into()],
            selection: SelectionMode::Single,
            where_expr: Some("key.shift".into()),
        };
        assert!(matches_condition(&cond, &MenuContext::sample_shift_file()));
        assert!(!matches_condition(&cond, &MenuContext::sample_file()));
        assert!(!matches_condition(&cond, &MenuContext::sample_folder()));
        cond.selection = SelectionMode::Multiple;
        cond.where_expr = Some("sel.count > 1".into());
        let ctx = MenuContext::sample_multi_select();
        assert!(!matches_condition(&cond, &ctx));
        cond.extensions.push("toml".into());
        assert!(matches_condition(&cond, &ctx));
        cond.where_expr = Some("typo".into());
        assert!(!matches_condition(&cond, &ctx));
    }
}
