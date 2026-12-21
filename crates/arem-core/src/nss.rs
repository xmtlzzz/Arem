//! Best-effort Nilesoft Shell `.nss` to Arem TOML conversion.
//!
//! The converter is pure and offline: it never executes commands or mutates
//! configuration. Unsupported constructs are reported as non-fatal warnings
//! with their original line number and expression.

use serde::Serialize;
use thiserror::Error;

use crate::config::{
    ItemAction, MatchCondition, MenuItemRule, MenuPosition, NativeItemRule, NativeOperation,
    RuleKind, SelectionMode, SeparatorPosition, ShellKind, TargetKind,
};
use crate::menu::is_builtin_icon_key;
use crate::validate_native_find;

pub const MAX_INPUT_BYTES: usize = 256 * 1024;
pub const MAX_NESTING_DEPTH: usize = 8;
pub const MAX_CONVERTED_RULES: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NssWarning {
    pub line: usize,
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NssConversion {
    pub toml: String,
    pub items: Vec<MenuItemRule>,
    pub native_rules: Vec<NativeItemRule>,
    pub warnings: Vec<NssWarning>,
}

impl NssConversion {
    /// Total converted custom menu rules, including nested submenu children.
    pub fn item_count(&self) -> usize {
        count_menu_items(&self.items)
    }
}

fn count_menu_items(items: &[MenuItemRule]) -> usize {
    items
        .iter()
        .map(|item| 1 + count_menu_items(&item.children))
        .sum()
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum NssConvertError {
    #[error("input is too large: {bytes} bytes (maximum {limit} bytes)")]
    TooLarge { bytes: usize, limit: usize },
    #[error("nesting depth exceeds {limit} at line {line}")]
    NestingTooDeep { line: usize, limit: usize },
    #[error("converted item/rule limit of {limit} exceeded at line {line}")]
    TooManyRules { line: usize, limit: usize },
    #[error("malformed .nss at line {line}: {message}")]
    Malformed { line: usize, message: String },
    #[error("could not serialize converted TOML: {0}")]
    Serialize(String),
}

#[derive(Serialize)]
struct Fragment {
    items: Vec<MenuItemRule>,
    native_rules: Vec<NativeItemRule>,
}

/// Converts a Nilesoft Shell `.nss` document into a validated Arem TOML
/// fragment plus structured counts and warnings.
pub fn convert_nss_to_toml(source: &str) -> Result<NssConversion, NssConvertError> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(NssConvertError::TooLarge {
            bytes: source.len(),
            limit: MAX_INPUT_BYTES,
        });
    }
    let clean = strip_comments(source)?;
    let mut parser = Parser::new(&clean);
    let statements = parser.parse_block(0, false)?;
    let mut converter = Converter::default();
    let items = converter.convert_statements(&statements, false)?;
    converter.items = items;
    let fragment = Fragment {
        items: converter.items,
        native_rules: converter.native_rules,
    };
    let toml = if fragment.items.is_empty() && fragment.native_rules.is_empty() {
        String::new()
    } else {
        toml::to_string_pretty(&fragment)
            .map_err(|error| NssConvertError::Serialize(error.to_string()))?
    };
    Ok(NssConversion {
        toml,
        items: fragment.items,
        native_rules: fragment.native_rules,
        warnings: converter.warnings,
    })
}

#[derive(Clone, Debug)]
struct Prop {
    key: String,
    line: usize,
    value: String,
}

#[derive(Debug)]
enum Stmt {
    Call {
        name: String,
        line: usize,
        props: Vec<Prop>,
        block: Vec<Stmt>,
    },
    Assign {
        key: String,
        line: usize,
        value: String,
    },
    Unknown {
        name: String,
        line: usize,
    },
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
    line: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            pos: 0,
            line: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.input[self.pos..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
        }
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || matches!(ch, ';' | ',') {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn skip_horizontal(&mut self) {
        while let Some(ch) = self.peek() {
            if matches!(ch, ' ' | '\t' | '\r') {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn parse_block(
        &mut self,
        depth: usize,
        expect_close: bool,
    ) -> Result<Vec<Stmt>, NssConvertError> {
        if depth > MAX_NESTING_DEPTH {
            return Err(NssConvertError::NestingTooDeep {
                line: self.line,
                limit: MAX_NESTING_DEPTH,
            });
        }
        let mut statements = Vec::new();
        loop {
            self.skip_ws();
            let Some(ch) = self.peek() else {
                if expect_close {
                    return Err(NssConvertError::Malformed {
                        line: self.line,
                        message: "unterminated block".into(),
                    });
                }
                break;
            };
            if ch == '}' {
                self.bump();
                if expect_close {
                    break;
                }
                continue;
            }
            if ch == '{' {
                let line = self.line;
                self.bump();
                self.skip_block(depth + 1)?;
                statements.push(Stmt::Unknown {
                    name: "{".into(),
                    line,
                });
                continue;
            }
            let line = self.line;
            let name = self.read_identifier();
            if name.is_empty() {
                let mut raw = String::new();
                while let Some(next) = self.peek() {
                    if next.is_whitespace() || matches!(next, ';' | '{' | '}') {
                        break;
                    }
                    raw.push(next);
                    self.bump();
                }
                if raw.is_empty() {
                    self.bump();
                }
                statements.push(Stmt::Unknown { name: raw, line });
                continue;
            }
            self.skip_horizontal();
            if self.peek() == Some('=') {
                self.bump();
                self.skip_ws();
                let value = self.parse_value()?;
                statements.push(Stmt::Assign {
                    key: name,
                    line,
                    value,
                });
                continue;
            }
            let mut props = Vec::new();
            if self.peek() == Some('(') {
                self.bump();
                props = self.parse_properties()?;
            }
            self.skip_horizontal();
            let mut block = Vec::new();
            if self.peek() == Some('{') {
                self.bump();
                if is_supported_statement(&name) {
                    block = self.parse_block(depth + 1, true)?;
                } else {
                    self.skip_block(depth + 1)?;
                }
            } else if props.is_empty() {
                self.skip_statement_tail();
            }
            statements.push(Stmt::Call {
                name,
                line,
                props,
                block,
            });
        }
        Ok(statements)
    }

    fn skip_block(&mut self, depth: usize) -> Result<(), NssConvertError> {
        if depth > MAX_NESTING_DEPTH {
            return Err(NssConvertError::NestingTooDeep {
                line: self.line,
                limit: MAX_NESTING_DEPTH,
            });
        }
        let mut level = 1usize;
        let mut total_depth = depth;
        let mut quote = None;
        while let Some(ch) = self.bump() {
            if let Some(active) = quote {
                if ch == '\\' {
                    if let Some(next) = self.peek()
                        && (next == active || next == '\\')
                    {
                        self.bump();
                    }
                } else if ch == active {
                    quote = None;
                }
                continue;
            }
            match ch {
                '\'' | '"' => quote = Some(ch),
                '{' => {
                    level += 1;
                    total_depth += 1;
                    if total_depth > MAX_NESTING_DEPTH {
                        return Err(NssConvertError::NestingTooDeep {
                            line: self.line,
                            limit: MAX_NESTING_DEPTH,
                        });
                    }
                }
                '}' => {
                    level -= 1;
                    total_depth = total_depth.saturating_sub(1);
                    if level == 0 {
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        Err(NssConvertError::Malformed {
            line: self.line,
            message: "unterminated block".into(),
        })
    }

    fn skip_statement_tail(&mut self) {
        let mut quote = None;
        while let Some(ch) = self.peek() {
            if let Some(active) = quote {
                self.bump();
                if ch == '\\' {
                    if let Some(next) = self.peek()
                        && (next == active || next == '\\')
                    {
                        self.bump();
                    }
                } else if ch == active {
                    quote = None;
                }
                continue;
            }
            match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    self.bump();
                }
                '\n' | ';' | '}' => break,
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn read_identifier(&mut self) -> String {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                self.bump();
            } else {
                break;
            }
        }
        self.input[start..self.pos].to_owned()
    }

    fn read_property_key(&mut self) -> String {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_whitespace()
                || matches!(ch, '=' | ',' | ';' | ')' | '(' | '{' | '}' | '\'' | '"')
            {
                break;
            }
            self.bump();
        }
        self.input[start..self.pos].to_owned()
    }

    fn parse_properties(&mut self) -> Result<Vec<Prop>, NssConvertError> {
        let mut props = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                None => {
                    return Err(NssConvertError::Malformed {
                        line: self.line,
                        message: "unterminated property list".into(),
                    });
                }
                Some(')') => {
                    self.bump();
                    return Ok(props);
                }
                _ => {}
            }
            let line = self.line;
            let key = self.read_property_key();
            if key.is_empty() {
                let value = self.parse_value()?;
                props.push(Prop {
                    key: String::new(),
                    line,
                    value,
                });
                continue;
            }
            self.skip_horizontal();
            if self.peek() == Some('=') {
                self.bump();
                self.skip_ws();
                let value = self.parse_value()?;
                props.push(Prop { key, line, value });
            } else {
                props.push(Prop {
                    key,
                    line,
                    value: "true".into(),
                });
            }
        }
    }

    fn parse_value(&mut self) -> Result<String, NssConvertError> {
        match self.peek() {
            Some(quote @ ('\'' | '"')) => {
                let start_line = self.line;
                self.bump();
                let mut out = String::new();
                loop {
                    let Some(ch) = self.bump() else {
                        return Err(NssConvertError::Malformed {
                            line: start_line,
                            message: "unterminated string".into(),
                        });
                    };
                    if ch == quote {
                        return Ok(out);
                    }
                    if ch == '\\' {
                        if let Some(next) = self.peek()
                            && (next == quote || next == '\\')
                        {
                            out.push(self.bump().unwrap_or('\\'));
                            continue;
                        }
                        out.push('\\');
                    } else {
                        out.push(ch);
                    }
                }
            }
            _ => {
                let mut out = String::new();
                let mut depth = 0usize;
                while let Some(ch) = self.peek() {
                    if depth == 0 && (ch.is_whitespace() || matches!(ch, ',' | ';' | ')')) {
                        break;
                    }
                    if ch == '\'' || ch == '"' {
                        let quote = ch;
                        out.push(ch);
                        self.bump();
                        while let Some(inner) = self.bump() {
                            out.push(inner);
                            if inner == '\\' {
                                if let Some(next) = self.peek()
                                    && (next == quote || next == '\\')
                                {
                                    out.push(self.bump().unwrap_or('\\'));
                                }
                            } else if inner == quote {
                                break;
                            }
                        }
                        continue;
                    }
                    if matches!(ch, '(' | '[') {
                        depth += 1;
                    } else if matches!(ch, ')' | ']') {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                    }
                    out.push(ch);
                    self.bump();
                }
                if out.is_empty() {
                    return Err(NssConvertError::Malformed {
                        line: self.line,
                        message: "missing property value".into(),
                    });
                }
                Ok(out)
            }
        }
    }
}

fn is_supported_statement(name: &str) -> bool {
    ["item", "menu", "modify", "remove"]
        .iter()
        .any(|known| name.eq_ignore_ascii_case(known))
}

fn strip_comments(source: &str) -> Result<String, NssConvertError> {
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    let mut line = 1usize;
    let mut quote: Option<char> = None;
    let mut quote_line = 1usize;
    while let Some(ch) = chars.next() {
        if let Some(active) = quote {
            out.push(ch);
            if ch == '\n' {
                line += 1;
            }
            if ch == '\\' {
                if let Some(&next) = chars.peek()
                    && (next == active || next == '\\')
                {
                    let escaped = chars.next().unwrap_or('\\');
                    out.push(escaped);
                    if escaped == '\n' {
                        line += 1;
                    }
                }
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            quote_line = line;
            out.push(ch);
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'/') && !has_url_scheme_in_token(&out) {
            let _ = chars.next();
            out.push(' ');
            out.push(' ');
            while let Some(&next) = chars.peek() {
                if next == '\n' {
                    break;
                }
                let _ = chars.next();
                out.push(' ');
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            let start_line = line;
            let _ = chars.next();
            out.push(' ');
            out.push(' ');
            let mut closed = false;
            while let Some(comment) = chars.next() {
                if comment == '*' && chars.peek() == Some(&'/') {
                    let _ = chars.next();
                    out.push(' ');
                    out.push(' ');
                    closed = true;
                    break;
                }
                if comment == '\n' {
                    line += 1;
                    out.push('\n');
                } else {
                    out.push(' ');
                }
            }
            if !closed {
                return Err(NssConvertError::Malformed {
                    line: start_line,
                    message: "unterminated block comment".into(),
                });
            }
            continue;
        }
        if ch == '\n' {
            line += 1;
        }
        out.push(ch);
    }
    if quote.is_some() {
        return Err(NssConvertError::Malformed {
            line: quote_line,
            message: "unterminated string".into(),
        });
    }
    Ok(out)
}

fn has_url_scheme_in_token(out: &str) -> bool {
    let tail = out
        .rsplit(|ch: char| ch.is_whitespace() || matches!(ch, '(' | ')' | ',' | ';' | '{' | '}'))
        .next()
        .unwrap_or_default();
    tail.contains("://")
}

struct PropBag {
    entries: Vec<Option<Prop>>,
}

impl PropBag {
    fn new(props: Vec<Prop>) -> Self {
        Self {
            entries: props.into_iter().map(Some).collect(),
        }
    }

    fn take(&mut self, name: &str) -> Option<Prop> {
        let index = self.entries.iter().position(|entry| {
            entry
                .as_ref()
                .is_some_and(|prop| prop.key.trim().eq_ignore_ascii_case(name))
        })?;
        self.entries[index].take()
    }

    fn take_any(&mut self, names: &[&str]) -> Option<Prop> {
        let mut chosen = None;
        for name in names {
            if let Some(prop) = self.take(name)
                && chosen.is_none()
            {
                chosen = Some(prop);
            }
        }
        chosen
    }

    fn warn_remaining(&mut self, context: &str, warnings: &mut Vec<NssWarning>) {
        for prop in self.entries.iter_mut().filter_map(Option::take) {
            let key = if prop.key.trim().is_empty() {
                "(positional)".to_owned()
            } else {
                prop.key.trim().to_owned()
            };
            warnings.push(NssWarning {
                line: prop.line,
                code: "unsupported_property".into(),
                message: format!(
                    "Unsupported Nilesoft {context} property `{key}` at line {}; ignored.",
                    prop.line
                ),
            });
        }
    }
}

#[derive(Default)]
struct Counters {
    item: usize,
    menu: usize,
    modify: usize,
    remove: usize,
    separator: usize,
}

#[derive(Default)]
struct Converter {
    items: Vec<MenuItemRule>,
    native_rules: Vec<NativeItemRule>,
    warnings: Vec<NssWarning>,
    converted: usize,
    counters: Counters,
}

struct ConvertedItem {
    rule: MenuItemRule,
    sep: Option<SeparatorPosition>,
}

struct TemplateResult {
    text: String,
    unsupported: bool,
}

impl Converter {
    fn warn(&mut self, line: usize, code: &str, message: impl Into<String>) {
        self.warnings.push(NssWarning {
            line,
            code: code.into(),
            message: message.into(),
        });
    }

    fn reserve(&mut self, line: usize) -> Result<(), NssConvertError> {
        if self.converted >= MAX_CONVERTED_RULES {
            return Err(NssConvertError::TooManyRules {
                line,
                limit: MAX_CONVERTED_RULES,
            });
        }
        self.converted += 1;
        Ok(())
    }

    fn convert_statements(
        &mut self,
        statements: &[Stmt],
        in_menu: bool,
    ) -> Result<Vec<MenuItemRule>, NssConvertError> {
        let mut items = Vec::new();
        for statement in statements {
            match statement {
                Stmt::Call {
                    name,
                    line,
                    props,
                    block,
                } => {
                    if name.eq_ignore_ascii_case("item") {
                        if let Some(converted) = self.convert_item(*line, props, block)? {
                            self.push_with_separators(&mut items, converted, *line)?;
                        }
                    } else if name.eq_ignore_ascii_case("menu") {
                        if let Some(converted) = self.convert_menu(*line, props, block)? {
                            self.push_with_separators(&mut items, converted, *line)?;
                        }
                    } else if name.eq_ignore_ascii_case("modify")
                        || name.eq_ignore_ascii_case("remove")
                    {
                        if in_menu {
                            self.warn(
                                *line,
                                "unsupported_statement",
                                format!(
                                    "Nilesoft `{name}` inside a menu is not supported at line {line}; move it to the top level."
                                ),
                            );
                        } else if let Some(rule) = self.convert_native(name, *line, props, block)? {
                            self.native_rules.push(rule);
                        }
                    } else {
                        let display = if name.is_empty() { "(unnamed)" } else { name };
                        self.warn(
                            *line,
                            "unsupported_statement",
                            format!(
                                "Unsupported Nilesoft statement `{display}` at line {line}; skipped. Arem converts item, menu, modify and remove."
                            ),
                        );
                    }
                }
                Stmt::Assign { key, line, .. } => {
                    self.warn(
                        *line,
                        "unsupported_statement",
                        format!(
                            "Unsupported Nilesoft assignment `{key} = ...` at line {line}; skipped."
                        ),
                    );
                }
                Stmt::Unknown { name, line } => {
                    let display = if name.is_empty() { "(syntax)" } else { name };
                    self.warn(
                        *line,
                        "unsupported_statement",
                        format!("Unsupported Nilesoft syntax `{display}` at line {line}; skipped."),
                    );
                }
            }
        }
        Ok(items)
    }

    fn push_with_separators(
        &mut self,
        out: &mut Vec<MenuItemRule>,
        converted: ConvertedItem,
        line: usize,
    ) -> Result<(), NssConvertError> {
        let ConvertedItem { rule, sep } = converted;
        let before = matches!(
            sep,
            Some(SeparatorPosition::Before | SeparatorPosition::Both)
        );
        let after = matches!(
            sep,
            Some(SeparatorPosition::After | SeparatorPosition::Both)
        );
        let condition = rule.condition.clone();
        let position = rule.position;
        let enabled = rule.enabled;
        if before {
            let separator = self.make_separator(&condition, position, enabled, line)?;
            out.push(separator);
        }
        out.push(rule);
        if after {
            let separator = self.make_separator(&condition, position, enabled, line)?;
            out.push(separator);
        }
        Ok(())
    }

    fn make_separator(
        &mut self,
        condition: &MatchCondition,
        position: MenuPosition,
        enabled: bool,
        line: usize,
    ) -> Result<MenuItemRule, NssConvertError> {
        self.reserve(line)?;
        self.counters.separator += 1;
        Ok(MenuItemRule {
            id: format!("nss-separator-{}", self.counters.separator),
            title: String::new(),
            icon: None,
            enabled,
            kind: RuleKind::Separator,
            position,
            condition: condition.clone(),
            action: None,
            children: Vec::new(),
        })
    }

    fn convert_item(
        &mut self,
        line: usize,
        props: &[Prop],
        block: &[Stmt],
    ) -> Result<Option<ConvertedItem>, NssConvertError> {
        if !block.is_empty() {
            self.warn(
                line,
                "unsupported_block",
                format!("Nilesoft item block at line {line} is not supported; nested content was ignored."),
            );
        }
        let mut bag = PropBag::new(props.to_vec());
        let title_prop = bag.take("title");
        let cmd_prop = bag.take_any(&["cmd", "cmd-line", "command"]);
        let args_prop = bag.take("args");
        let pos_prop = bag.take("pos");
        let sep_prop = bag.take("sep");
        let vis_prop = bag.take("vis");
        let icon_prop = bag.take_any(&["image", "icon"]);
        let admin_prop = bag.take("admin");
        let hidden_prop = bag.take("hidden");
        let workdir_prop = bag.take_any(&["workdir", "working_dir"]);
        let condition = match self.take_condition(&mut bag, "item", true) {
            Some(condition) => condition,
            None => {
                bag.warn_remaining("item", &mut self.warnings);
                return Ok(None);
            }
        };
        bag.warn_remaining("item", &mut self.warnings);

        let title = match title_prop {
            Some(prop) => {
                let translated = self.translate_template(&prop.value, prop.line);
                if translated.unsupported {
                    return Ok(None);
                }
                translated.text.trim().to_owned()
            }
            None => String::new(),
        };
        let title = if title.is_empty() {
            "Nilesoft item".to_owned()
        } else {
            title
        };
        let icon = icon_prop
            .as_ref()
            .and_then(|prop| self.parse_icon_value(prop, "item"));
        let position = self.parse_menu_position(pos_prop.as_ref());
        let sep = self.parse_separator(sep_prop.as_ref());
        let enabled = self.parse_visibility(vis_prop.as_ref());
        let admin = self.parse_bool_prop(admin_prop.as_ref(), "admin", false);
        let hidden = self.parse_bool_prop(hidden_prop.as_ref(), "hidden", false);
        let Some(cmd_prop) = cmd_prop else {
            self.warn(
                line,
                "missing_command",
                format!("Nilesoft item at line {line} has no cmd/cmd-line/command; skipped."),
            );
            return Ok(None);
        };
        let Some(action) = self.build_item_action(
            &cmd_prop,
            args_prop.as_ref(),
            admin,
            hidden,
            workdir_prop.as_ref(),
        ) else {
            return Ok(None);
        };
        self.reserve(line)?;
        self.counters.item += 1;
        Ok(Some(ConvertedItem {
            rule: MenuItemRule {
                id: format!("nss-item-{}", self.counters.item),
                title,
                icon,
                enabled,
                kind: RuleKind::Item,
                position,
                condition,
                action: Some(action),
                children: Vec::new(),
            },
            sep,
        }))
    }

    fn convert_menu(
        &mut self,
        line: usize,
        props: &[Prop],
        block: &[Stmt],
    ) -> Result<Option<ConvertedItem>, NssConvertError> {
        let mut bag = PropBag::new(props.to_vec());
        let title_prop = bag.take("title");
        let pos_prop = bag.take("pos");
        let sep_prop = bag.take("sep");
        let vis_prop = bag.take("vis");
        let icon_prop = bag.take_any(&["image", "icon"]);
        let condition = match self.take_condition(&mut bag, "menu", true) {
            Some(condition) => condition,
            None => {
                bag.warn_remaining("menu", &mut self.warnings);
                return Ok(None);
            }
        };
        bag.warn_remaining("menu", &mut self.warnings);

        let title = match title_prop {
            Some(prop) => {
                let translated = self.translate_template(&prop.value, prop.line);
                if translated.unsupported {
                    return Ok(None);
                }
                translated.text.trim().to_owned()
            }
            None => String::new(),
        };
        let title = if title.is_empty() {
            "Nilesoft menu".to_owned()
        } else {
            title
        };
        let icon = icon_prop
            .as_ref()
            .and_then(|prop| self.parse_icon_value(prop, "menu"));
        let position = self.parse_menu_position(pos_prop.as_ref());
        let sep = self.parse_separator(sep_prop.as_ref());
        let enabled = self.parse_visibility(vis_prop.as_ref());
        self.reserve(line)?;
        self.counters.menu += 1;
        let id = format!("nss-menu-{}", self.counters.menu);
        let children = self.convert_statements(block, true)?;
        Ok(Some(ConvertedItem {
            rule: MenuItemRule {
                id,
                title,
                icon,
                enabled,
                kind: RuleKind::SubMenu,
                position,
                condition,
                action: None,
                children,
            },
            sep,
        }))
    }

    fn convert_native(
        &mut self,
        name: &str,
        line: usize,
        props: &[Prop],
        block: &[Stmt],
    ) -> Result<Option<NativeItemRule>, NssConvertError> {
        let is_remove = name.eq_ignore_ascii_case("remove");
        let context = if is_remove { "remove" } else { "modify" };
        let mut all_props = props.to_vec();
        self.collect_block_props(block, &mut all_props);
        let mut bag = PropBag::new(all_props);
        let find_prop = bag.take("find");
        let mut title_prop = bag.take("title");
        let menu_prop = bag.take_any(&["menu", "submenu"]);
        let pos_prop = bag.take("pos");
        let sep_prop = bag.take("sep");
        let vis_prop = bag.take("vis");
        let icon_prop = bag.take_any(&["image", "icon"]);
        let condition = match self.take_condition(&mut bag, context, false) {
            Some(condition) => condition,
            None => {
                bag.warn_remaining(context, &mut self.warnings);
                return Ok(None);
            }
        };
        bag.warn_remaining(context, &mut self.warnings);

        let icon = icon_prop
            .as_ref()
            .and_then(|prop| self.parse_icon_value(prop, context));
        let mut rule_find = Vec::new();
        let mut rule_title = None;
        let mut has_selector = false;
        if let Some(prop) = find_prop {
            let value = prop.value.trim();
            if value.is_empty() || value.contains('@') || value.contains('(') || value.contains('=')
            {
                self.warn(
                    prop.line,
                    "unsupported_find",
                    format!(
                        "Unsupported Nilesoft find selector `{value}` at line {}; add the native rule manually.",
                        prop.line
                    ),
                );
            } else {
                let patterns: Vec<String> = value
                    .split('|')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned)
                    .collect();
                if patterns.is_empty() || validate_native_find(&patterns).is_err() {
                    self.warn(
                        prop.line,
                        "unsupported_find",
                        format!(
                            "Unsupported Nilesoft find selector `{value}` at line {}; add the native rule manually.",
                            prop.line
                        ),
                    );
                } else {
                    rule_find = patterns;
                    has_selector = true;
                }
            }
        }
        if is_remove
            && rule_find.is_empty()
            && let Some(prop) = title_prop.take()
        {
            let value = prop.value.trim();
            let patterns = vec![value.to_owned()];
            if value.is_empty() || validate_native_find(&patterns).is_err() {
                self.warn(
                    prop.line,
                    "unsupported_find",
                    format!(
                        "Unsupported Nilesoft title selector `{value}` at line {}; add the native rule manually.",
                        prop.line
                    ),
                );
            } else {
                rule_title = Some(value.to_owned());
                has_selector = true;
            }
        }
        let condition_selector = !condition.targets.is_empty()
            || condition.selection != SelectionMode::Any
            || !condition.extensions.is_empty()
            || condition.where_expr.is_some();
        if !has_selector && !condition_selector {
            self.warn(
                line,
                "missing_selector",
                format!(
                    "Nilesoft {context} at line {line} has no find/title/where/type/mode selector; skipped."
                ),
            );
            return Ok(None);
        }

        let vis_value = vis_prop
            .as_ref()
            .map(|prop| prop.value.trim().to_ascii_lowercase());
        let vis_remove = matches!(
            vis_value.as_deref(),
            Some("remove" | "removed" | "hide" | "hidden")
        );
        if let (Some(prop), Some(value)) = (vis_prop.as_ref(), vis_value.as_deref())
            && !matches!(
                value,
                "" | "show"
                    | "default"
                    | "normal"
                    | "true"
                    | "1"
                    | "remove"
                    | "removed"
                    | "hide"
                    | "hidden"
            )
        {
            self.warn(
                prop.line,
                "unsupported_visibility",
                format!(
                    "Unsupported Nilesoft visibility `{value}` on {context} at line {}; only remove/hide is supported for native rules.",
                    prop.line
                ),
            );
        }

        let sep_position = self.parse_separator(sep_prop.as_ref());
        let mut operation = None;
        if is_remove || vis_remove {
            operation = Some(NativeOperation::Hide);
            self.warn_conflicts(
                context,
                &[
                    title_prop.as_ref().map(|prop| (prop.line, "title")),
                    menu_prop.as_ref().map(|prop| (prop.line, "menu")),
                    pos_prop.as_ref().map(|prop| (prop.line, "pos")),
                    sep_prop.as_ref().map(|prop| (prop.line, "sep")),
                ],
            );
            if icon_prop.is_some() {
                self.warn(
                    icon_prop.as_ref().map_or(line, |prop| prop.line),
                    "unsupported_property",
                    format!("Nilesoft {context} image/icon is ignored for a Hide operation."),
                );
            }
        } else if let Some(prop) = title_prop.as_ref() {
            let translated = self.translate_template(&prop.value, prop.line);
            if translated.unsupported {
                return Ok(None);
            }
            let new_title = translated.text.trim().to_owned();
            if new_title.is_empty() {
                self.warn(
                    prop.line,
                    "unsupported_property",
                    format!(
                        "Nilesoft {context} title at line {} is empty; skipped.",
                        prop.line
                    ),
                );
                return Ok(None);
            }
            operation = Some(NativeOperation::Rename {
                new_title,
                new_icon: icon.clone(),
            });
            self.warn_conflicts(
                context,
                &[
                    menu_prop.as_ref().map(|prop| (prop.line, "menu")),
                    pos_prop.as_ref().map(|prop| (prop.line, "pos")),
                    sep_prop.as_ref().map(|prop| (prop.line, "sep")),
                ],
            );
        } else if let Some(prop) = menu_prop.as_ref() {
            let translated = self.translate_template(&prop.value, prop.line);
            if translated.unsupported {
                return Ok(None);
            }
            let submenu_title = translated.text.trim().to_owned();
            if submenu_title.is_empty() {
                self.warn(
                    prop.line,
                    "unsupported_property",
                    format!(
                        "Nilesoft {context} menu at line {} is empty; skipped.",
                        prop.line
                    ),
                );
                return Ok(None);
            }
            operation = Some(NativeOperation::MoveToSubmenu {
                submenu_title,
                submenu_icon: icon.clone(),
            });
            self.warn_conflicts(
                context,
                &[
                    pos_prop.as_ref().map(|prop| (prop.line, "pos")),
                    sep_prop.as_ref().map(|prop| (prop.line, "sep")),
                ],
            );
        } else if let Some(prop) = pos_prop.as_ref() {
            let value = prop.value.trim().to_ascii_lowercase();
            match value.as_str() {
                "top" => {
                    operation = Some(NativeOperation::PromoteToTop);
                }
                "bottom" => {
                    operation = Some(NativeOperation::PinToBottom);
                }
                _ => {
                    self.warn(
                        prop.line,
                        "unsupported_position",
                        format!(
                            "Unsupported Nilesoft {context} position `{}` at line {}; only top and bottom map to native rules.",
                            prop.value.trim(),
                            prop.line
                        ),
                    );
                }
            }
            if operation.is_some()
                && let Some(sep) = sep_prop.as_ref()
            {
                self.warn(
                    sep.line,
                    "conflicting_operation",
                    format!(
                        "Nilesoft {context} property `sep` at line {} was ignored because `pos` was also set.",
                        sep.line
                    ),
                );
            }
        } else if let Some(position) = sep_position {
            operation = Some(NativeOperation::AddSeparator { position });
        }
        let Some(operation) = operation else {
            self.warn(
                line,
                "missing_operation",
                format!(
                    "Nilesoft {context} at line {line} has no supported operation (title/menu/pos/sep/vis=remove); skipped."
                ),
            );
            return Ok(None);
        };
        self.reserve(line)?;
        let id = if is_remove {
            self.counters.remove += 1;
            format!("nss-remove-{}", self.counters.remove)
        } else {
            self.counters.modify += 1;
            format!("nss-modify-{}", self.counters.modify)
        };
        Ok(Some(NativeItemRule {
            id,
            enabled: true,
            verb: None,
            title: rule_title,
            find: rule_find,
            parent_path: None,
            condition,
            operation,
        }))
    }

    fn warn_conflicts(&mut self, context: &str, properties: &[Option<(usize, &'static str)>]) {
        for property in properties.iter().flatten() {
            let (line, name) = property;
            self.warn(
                *line,
                "conflicting_operation",
                format!(
                    "Nilesoft {context} property `{name}` at line {line} was ignored because another operation took precedence."
                ),
            );
        }
    }

    fn collect_block_props(&mut self, block: &[Stmt], out: &mut Vec<Prop>) {
        for statement in block {
            match statement {
                Stmt::Assign { key, line, value } => out.push(Prop {
                    key: key.clone(),
                    line: *line,
                    value: value.clone(),
                }),
                Stmt::Call { name, line, .. } => self.warn(
                    *line,
                    "unsupported_statement",
                    format!(
                        "Unsupported Nilesoft statement `{name}` inside a modify/remove block at line {line}; skipped."
                    ),
                ),
                Stmt::Unknown { name, line } => self.warn(
                    *line,
                    "unsupported_statement",
                    format!(
                        "Unsupported Nilesoft syntax `{name}` inside a modify/remove block at line {line}; skipped."
                    ),
                ),
            }
        }
    }

    fn take_condition(
        &mut self,
        bag: &mut PropBag,
        context: &str,
        include_find_filter: bool,
    ) -> Option<MatchCondition> {
        let type_prop = bag.take("type");
        let mode_prop = bag.take("mode");
        let ext_prop = bag.take_any(&["ext", "filter"]);
        let where_prop = bag.take("where");
        let find_prop = if include_find_filter {
            bag.take("find")
        } else {
            None
        };
        let targets = self.parse_targets(type_prop.as_ref(), context);
        let selection = self.parse_selection_mode(mode_prop.as_ref());
        let mut extensions: Option<Vec<String>> = None;
        if let Some(prop) = ext_prop.as_ref() {
            match parse_extension_value(&prop.value).or_else(|| parse_where_extension(&prop.value))
            {
                Some(list) => {
                    if !merge_extensions(&mut extensions, list) {
                        self.warn(
                            prop.line,
                            "conflicting_filters",
                            format!(
                                "Conflicting Nilesoft extension filters at line {}; rule skipped.",
                                prop.line
                            ),
                        );
                        return None;
                    }
                }
                None => self.warn(
                    prop.line,
                    "unsupported_extension_filter",
                    format!(
                        "Unsupported Nilesoft extension filter `{}` at line {}; add it manually.",
                        prop.value.trim(),
                        prop.line
                    ),
                ),
            }
        }
        if let Some(prop) = where_prop.as_ref() {
            match parse_where_extension(&prop.value)
                .or_else(|| parse_extension_value(&prop.value))
            {
                Some(list) => {
                    if !merge_extensions(&mut extensions, list) {
                        self.warn(
                            prop.line,
                            "conflicting_filters",
                            format!(
                                "Conflicting Nilesoft where filters at line {}; rule skipped.",
                                prop.line
                            ),
                        );
                        return None;
                    }
                }
                None => self.warn(
                    prop.line,
                    "unsupported_where",
                    format!(
                        "Unsupported Nilesoft where expression `{}` at line {}; add the condition manually.",
                        prop.value.trim(),
                        prop.line
                    ),
                ),
            }
        }
        if let Some(prop) = find_prop.as_ref() {
            let parsed =
                parse_extension_value(&prop.value).or_else(|| parse_where_extension(&prop.value));
            match parsed {
                Some(list) => {
                    if !merge_extensions(&mut extensions, list) {
                        self.warn(
                            prop.line,
                            "conflicting_filters",
                            format!(
                                "Conflicting Nilesoft find filters at line {}; rule skipped.",
                                prop.line
                            ),
                        );
                        return None;
                    }
                }
                None => self.warn(
                    prop.line,
                    "unsupported_find",
                    format!(
                        "Unsupported Nilesoft find expression `{}` at line {}; add the condition manually.",
                        prop.value.trim(),
                        prop.line
                    ),
                ),
            }
        }
        Some(MatchCondition {
            targets,
            extensions: extensions.unwrap_or_default(),
            selection,
            where_expr: None,
        })
    }

    fn parse_targets(&mut self, prop: Option<&Prop>, context: &str) -> Vec<TargetKind> {
        let Some(prop) = prop else {
            return Vec::new();
        };
        let raw = prop.value.trim();
        if raw.is_empty() {
            return Vec::new();
        }
        let mut targets = Vec::new();
        let mut any = false;
        for token in raw.split(|ch: char| ch.is_whitespace() || matches!(ch, '|' | ',' | ';')) {
            let value = token.trim();
            if value.is_empty() {
                continue;
            }
            match value.to_ascii_lowercase().as_str() {
                "*" | "any" | "all" => any = true,
                "file" | "files" => push_target(&mut targets, TargetKind::File),
                "dir" | "dirs" | "directory" | "directories" | "folder" | "folders" => {
                    push_target(&mut targets, TargetKind::Directory)
                }
                "back" | "background" => push_target(&mut targets, TargetKind::Background),
                "desktop" => push_target(&mut targets, TargetKind::Desktop),
                "drive" | "drives" => push_target(&mut targets, TargetKind::Drive),
                "taskbar" => push_target(&mut targets, TargetKind::Taskbar),
                "virtual" => push_target(&mut targets, TargetKind::Virtual),
                "multiple" | "multi" => push_target(&mut targets, TargetKind::Multiple),
                other => self.warn(
                    prop.line,
                    "unsupported_type",
                    format!(
                        "Unsupported Nilesoft {context} target type `{other}` in `{}` at line {}; ignored.",
                        prop.value.trim(),
                        prop.line
                    ),
                ),
            }
        }
        if any { Vec::new() } else { targets }
    }

    fn parse_selection_mode(&mut self, prop: Option<&Prop>) -> SelectionMode {
        let Some(prop) = prop else {
            return SelectionMode::Any;
        };
        match prop.value.trim().to_ascii_lowercase().as_str() {
            "" | "any" | "all" | "*" | "default" => SelectionMode::Any,
            "single" => SelectionMode::Single,
            "multiple" | "multi" => SelectionMode::Multiple,
            "multi_unique" | "multi-unique" | "same_extension" | "same-extension" => {
                SelectionMode::SameExtension
            }
            _ => {
                self.warn(
                    prop.line,
                    "unsupported_mode",
                    format!(
                        "Unsupported Nilesoft mode `{}` at line {}; defaulting to any selection.",
                        prop.value.trim(),
                        prop.line
                    ),
                );
                SelectionMode::Any
            }
        }
    }

    fn parse_menu_position(&mut self, prop: Option<&Prop>) -> MenuPosition {
        let Some(prop) = prop else {
            return MenuPosition::Middle;
        };
        match prop.value.trim().to_ascii_lowercase().as_str() {
            "top" => MenuPosition::Top,
            "bottom" => MenuPosition::Bottom,
            "" | "middle" | "center" | "default" | "none" => MenuPosition::Middle,
            _ => {
                self.warn(
                    prop.line,
                    "unsupported_position",
                    format!(
                        "Unsupported Nilesoft position `{}` at line {}; defaulting to middle.",
                        prop.value.trim(),
                        prop.line
                    ),
                );
                MenuPosition::Middle
            }
        }
    }

    fn parse_separator(&mut self, prop: Option<&Prop>) -> Option<SeparatorPosition> {
        let prop = prop?;
        match prop.value.trim().to_ascii_lowercase().as_str() {
            "before" => Some(SeparatorPosition::Before),
            "after" => Some(SeparatorPosition::After),
            "both" | "all" => Some(SeparatorPosition::Both),
            "" | "none" | "no" | "false" | "middle" => None,
            _ => {
                self.warn(
                    prop.line,
                    "unsupported_separator",
                    format!(
                        "Unsupported Nilesoft separator `{}` at line {}; ignored.",
                        prop.value.trim(),
                        prop.line
                    ),
                );
                None
            }
        }
    }

    fn parse_visibility(&mut self, prop: Option<&Prop>) -> bool {
        let Some(prop) = prop else {
            return true;
        };
        match prop.value.trim().to_ascii_lowercase().as_str() {
            "show" | "default" | "normal" | "true" | "1" | "visible" => true,
            "disable" | "disabled" | "remove" | "removed" | "hide" | "hidden" | "false" | "0" => {
                false
            }
            _ => {
                self.warn(
                    prop.line,
                    "unsupported_visibility",
                    format!(
                        "Unsupported Nilesoft visibility `{}` at line {}; ignored.",
                        prop.value.trim(),
                        prop.line
                    ),
                );
                true
            }
        }
    }

    fn parse_bool_prop(&mut self, prop: Option<&Prop>, name: &str, default: bool) -> bool {
        let Some(prop) = prop else {
            return default;
        };
        match prop.value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" | "" => true,
            "false" | "0" | "no" | "off" => false,
            _ => {
                self.warn(
                    prop.line,
                    "unsupported_property",
                    format!(
                        "Invalid boolean value `{}` for Nilesoft property `{name}` at line {}; using {default}.",
                        prop.value.trim(),
                        prop.line
                    ),
                );
                default
            }
        }
    }

    fn parse_icon_value(&mut self, prop: &Prop, context: &str) -> Option<String> {
        let trimmed = prop.value.trim();
        if trimmed.is_empty() {
            return None;
        }
        let simple = trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ' '));
        if !simple {
            self.warn(
                prop.line,
                "unsupported_icon",
                format!(
                    "Unsupported Nilesoft {context} image/icon expression `{trimmed}` at line {}; add the icon manually.",
                    prop.line
                ),
            );
            return None;
        }
        let lower = trimmed.to_ascii_lowercase().replace(' ', "-");
        let mapped = match lower.as_str() {
            "cmd" | "powershell" | "pwsh" | "shell" | "console" | "terminal" | "wt" => "terminal",
            "rename" | "write" => "edit",
            "delete" | "remove" | "bin" => "trash",
            "properties" | "property" | "details" | "about" => "info",
            "computer" | "this-pc" | "pc" => "windows",
            "picture" | "image" | "photo" | "images" | "document" | "documents" | "text" => "file",
            "paste" => "clipboard",
            "gear" | "cog" => "settings",
            "open-folder" => "folder-open",
            "zip" => "archive",
            "url" | "shortcut" => "link",
            "web" | "internet" | "browser" => "globe",
            "find" => "search",
            "favorite" => "star",
            "admin" => "shield",
            "tool" | "tools" => "wrench",
            "develop" | "vscode" => "code",
            "run" => "play",
            "reload" => "refresh",
            "profile" => "user",
            "group" => "users",
            "share" => "network",
            "disk" => "drive",
            "print" => "printer",
            other => other,
        };
        let canonical =
            crate::context::native_command(mapped).map_or(mapped, |command| command.icon);
        if is_builtin_icon_key(canonical) {
            Some(canonical.to_owned())
        } else {
            self.warn(
                prop.line,
                "unsupported_icon",
                format!(
                    "Unknown Nilesoft {context} icon name `{trimmed}` at line {}; add the icon manually.",
                    prop.line
                ),
            );
            None
        }
    }

    fn translate_template(&mut self, template: &str, line: usize) -> TemplateResult {
        let mut output = String::with_capacity(template.len());
        let mut rest = template;
        let mut unsupported = false;
        while let Some((before, after_at)) = rest.split_once('@') {
            output.push_str(before);
            let Some(first) = after_at.chars().next() else {
                output.push('@');
                rest = "";
                break;
            };
            if !(first.is_ascii_alphabetic() || first == '_') {
                output.push('@');
                rest = after_at;
                continue;
            }
            let token_end = template_token_end(after_at);
            let token = &after_at[..token_end];
            let tail = &after_at[token_end..];
            if tail.starts_with('(') {
                let call_len = call_expression_len(tail);
                let full = &after_at[..token_end + call_len];
                self.warn(
                    line,
                    "unsupported_template",
                    format!(
                        "Unsupported Nilesoft template expression `@{full}` at line {line}; review manually."
                    ),
                );
                unsupported = true;
                output.push('@');
                output.push_str(full);
                rest = &after_at[token_end + call_len..];
                continue;
            }
            let lower = token.to_ascii_lowercase();
            if let Some(mapped) = map_template_variable(&lower) {
                output.push_str(mapped);
            } else if is_native_template_variable(token, &lower) {
                output.push('@');
                output.push_str(token);
            } else {
                self.warn(
                    line,
                    "unsupported_template",
                    format!(
                        "Unsupported Nilesoft template variable `@{token}` at line {line}; left unchanged for review."
                    ),
                );
                unsupported = true;
                output.push('@');
                output.push_str(token);
            }
            rest = tail;
        }
        output.push_str(rest);
        TemplateResult {
            text: output,
            unsupported,
        }
    }

    fn check_template(&mut self, value: &str, line: usize) -> Option<String> {
        let result = self.translate_template(value, line);
        if result.unsupported {
            None
        } else {
            Some(result.text)
        }
    }

    fn build_item_action(
        &mut self,
        cmd_prop: &Prop,
        args_prop: Option<&Prop>,
        admin: bool,
        hidden: bool,
        workdir_prop: Option<&Prop>,
    ) -> Option<ItemAction> {
        let raw = cmd_prop.value.trim();
        let line = cmd_prop.line;
        if raw.is_empty() {
            self.warn(
                line,
                "missing_command",
                format!("Nilesoft item command at line {line} is empty; skipped."),
            );
            return None;
        }
        let lower = raw.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            let url = self.check_template(raw, line)?;
            self.warn_unused_action_props(
                "URL command",
                line,
                args_prop,
                workdir_prop,
                (admin, hidden),
            );
            return Some(ItemAction::OpenUrl { url });
        }
        if lower.starts_with("cmd.clip(") || lower.starts_with("clip(") || lower == "cmd.clip" {
            let Some(clip) = clipboard_expression(raw) else {
                self.warn(
                    line,
                    "unsupported_command",
                    format!(
                        "Malformed Nilesoft clipboard command `{raw}` at line {line}; skipped."
                    ),
                );
                return None;
            };
            let args_were_used = clip.trim().is_empty()
                && args_prop.is_some_and(|prop| !prop.value.trim().is_empty());
            let source = if clip.trim().is_empty() {
                match args_prop {
                    Some(prop) if !prop.value.trim().is_empty() => prop.value.trim(),
                    _ => {
                        self.warn(
                            line,
                            "unsupported_command",
                            format!(
                                "Nilesoft clipboard command at line {line} has no content; skipped."
                            ),
                        );
                        return None;
                    }
                }
            } else {
                clip.trim()
            };
            let inner = strip_wrapping_quotes(source);
            let template = self.check_template(inner, line)?;
            if template.trim().is_empty() {
                self.warn(
                    line,
                    "unsupported_command",
                    format!("Nilesoft clipboard command at line {line} is empty; skipped."),
                );
                return None;
            }
            self.warn_unused_action_props(
                "clipboard command",
                line,
                if args_were_used { None } else { args_prop },
                workdir_prop,
                (admin, hidden),
            );
            return Some(ItemAction::CopyText { template });
        }

        let Some((first_word, rest)) = split_first_word(raw) else {
            self.warn(
                line,
                "missing_command",
                format!("Nilesoft item command at line {line} is empty; skipped."),
            );
            return None;
        };
        let first_lower = first_word.to_ascii_lowercase();
        if matches!(first_lower.as_str(), "cmd" | "cmd.exe")
            && let Some((script, keep_open)) = extract_cmd_script(rest)
        {
            let script = self.check_template(script.trim(), line)?;
            if script.trim().is_empty() {
                self.warn(
                    line,
                    "missing_command",
                    format!("Nilesoft cmd command at line {line} has no script; skipped."),
                );
                return None;
            }
            if args_prop.is_some_and(|prop| !prop.value.trim().is_empty()) {
                self.warn(
                    line,
                    "unsupported_property",
                    "Nilesoft `args` is ignored for a cmd shell command; include it in `cmd`.",
                );
            }
            if workdir_prop.is_some() {
                self.warn(
                    line,
                    "unsupported_property",
                    "Nilesoft `workdir` is ignored for a shell command; Arem uses the selection directory.",
                );
            }
            if hidden {
                self.warn(
                    line,
                    "unsupported_property",
                    "Nilesoft `hidden` is ignored for a shell command.",
                );
            }
            return Some(ItemAction::ShellCommand {
                script,
                shell: ShellKind::Cmd,
                keep_open,
                admin,
            });
        }
        if matches!(
            first_lower.as_str(),
            "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
        ) && let Some((script, keep_open)) = extract_powershell_script(rest)
        {
            let script = self.check_template(script.trim(), line)?;
            if script.trim().is_empty() {
                self.warn(
                    line,
                    "missing_command",
                    format!("Nilesoft PowerShell command at line {line} has no script; skipped."),
                );
                return None;
            }
            if args_prop.is_some_and(|prop| !prop.value.trim().is_empty()) {
                self.warn(
                    line,
                    "unsupported_property",
                    "Nilesoft `args` is ignored for a PowerShell shell command; include it in `cmd`.",
                );
            }
            if workdir_prop.is_some() {
                self.warn(
                    line,
                    "unsupported_property",
                    "Nilesoft `workdir` is ignored for a shell command; Arem uses the selection directory.",
                );
            }
            if hidden {
                self.warn(
                    line,
                    "unsupported_property",
                    "Nilesoft `hidden` is ignored for a shell command.",
                );
            }
            return Some(ItemAction::ShellCommand {
                script,
                shell: ShellKind::PowerShell,
                keep_open,
                admin,
            });
        }
        if has_unquoted_shell_operator(raw) || starts_with_shell_builtin(raw) {
            let script = self.check_template(raw, line)?;
            if script.trim().is_empty() {
                self.warn(
                    line,
                    "missing_command",
                    format!("Nilesoft shell command at line {line} is empty; skipped."),
                );
                return None;
            }
            if args_prop.is_some_and(|prop| !prop.value.trim().is_empty()) {
                self.warn(
                    line,
                    "unsupported_property",
                    "Nilesoft `args` is ignored for a shell command; include it in `cmd`.",
                );
            }
            if workdir_prop.is_some() {
                self.warn(
                    line,
                    "unsupported_property",
                    "Nilesoft `workdir` is ignored for a shell command; Arem uses the selection directory.",
                );
            }
            if hidden {
                self.warn(
                    line,
                    "unsupported_property",
                    "Nilesoft `hidden` is ignored for a shell command.",
                );
            }
            return Some(ItemAction::ShellCommand {
                script,
                shell: ShellKind::Cmd,
                keep_open: false,
                admin,
            });
        }

        let translated = self.check_template(raw, line)?;
        let mut tokens = crate::split_args_line(&translated);
        if tokens.is_empty() {
            self.warn(
                line,
                "missing_command",
                format!("Nilesoft item command at line {line} has no program; skipped."),
            );
            return None;
        }
        let program = tokens.remove(0);
        if program.trim().is_empty() {
            self.warn(
                line,
                "missing_command",
                format!("Nilesoft item command at line {line} has an empty program; skipped."),
            );
            return None;
        }
        let mut args = tokens;
        if let Some(prop) = args_prop {
            let translated_args = self.check_template(&prop.value, prop.line)?;
            args.extend(crate::split_args_line(&translated_args));
        }
        let working_dir = match workdir_prop {
            Some(prop) => {
                let translated = self.check_template(&prop.value, prop.line)?;
                let trimmed = translated.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
            None => None,
        };
        Some(ItemAction::Launch {
            program,
            args,
            working_dir,
            admin,
            hidden,
            for_each: false,
        })
    }

    fn warn_unused_action_props(
        &mut self,
        action: &str,
        line: usize,
        args_prop: Option<&Prop>,
        workdir_prop: Option<&Prop>,
        flags: (bool, bool),
    ) {
        if args_prop.is_some_and(|prop| !prop.value.trim().is_empty()) {
            self.warn(
                line,
                "unsupported_property",
                format!("Nilesoft `args` is ignored for a {action}."),
            );
        }
        if workdir_prop.is_some() {
            self.warn(
                line,
                "unsupported_property",
                format!("Nilesoft `workdir` is ignored for a {action}."),
            );
        }
        if flags.0 || flags.1 {
            self.warn(
                line,
                "unsupported_property",
                format!("Nilesoft `admin`/`hidden` is ignored for a {action}."),
            );
        }
    }
}

fn push_target(targets: &mut Vec<TargetKind>, kind: TargetKind) {
    if !targets.contains(&kind) {
        targets.push(kind);
    }
}

fn merge_extensions(current: &mut Option<Vec<String>>, next: Vec<String>) -> bool {
    match current {
        None => {
            *current = Some(next);
            true
        }
        Some(existing) => {
            existing.retain(|extension| {
                next.iter()
                    .any(|candidate| candidate.eq_ignore_ascii_case(extension))
            });
            !existing.is_empty()
        }
    }
}

fn parse_extension_value(expr: &str) -> Option<Vec<String>> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut extensions = Vec::new();
    for raw in trimmed.split(|ch: char| ch.is_whitespace() || matches!(ch, '|' | ',' | ';')) {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        let token = token
            .strip_prefix("*.")
            .or_else(|| token.strip_prefix('.'))
            .or_else(|| token.strip_prefix('*'))
            .unwrap_or(token);
        if token.is_empty()
            || token.len() > 32
            || token
                .chars()
                .any(|ch| !ch.is_alphanumeric() && !matches!(ch, '_' | '-'))
        {
            return None;
        }
        let lower = token.to_lowercase();
        if !extensions
            .iter()
            .any(|existing: &String| existing == &lower)
        {
            extensions.push(lower);
        }
    }
    (!extensions.is_empty()).then_some(extensions)
}

fn parse_where_extension(expr: &str) -> Option<Vec<String>> {
    let trimmed = strip_outer_parens(expr.trim());
    if trimmed.is_empty() {
        return None;
    }
    let mut extensions = Vec::new();
    for part in split_top_level(trimmed, "||") {
        let term = strip_outer_parens(part.trim());
        if term.is_empty() || term.contains("&&") {
            return None;
        }
        let (left, right) = term.split_once("==")?;
        let left = left.trim();
        let right = right.trim();
        if !is_ext_identifier(left) && !is_ext_identifier(right) {
            return None;
        }
        let literal = if is_ext_identifier(left) { right } else { left };
        let inner = strip_quotes(literal)?;
        let parsed = parse_extension_value(inner)?;
        for extension in parsed {
            if !extensions
                .iter()
                .any(|existing: &String| existing == &extension)
            {
                extensions.push(extension);
            }
        }
    }
    (!extensions.is_empty()).then_some(extensions)
}

fn is_ext_identifier(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "sel.file.ext" | "file.ext" | "sel.ext" | "ext"
    )
}

fn strip_quotes(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    let bytes = trimmed.as_bytes();
    let first = *bytes.first()?;
    let last = *bytes.last()?;
    if trimmed.len() >= 2 && first == last && matches!(first, b'\'' | b'"') {
        Some(&trimmed[1..trimmed.len() - 1])
    } else {
        Some(trimmed)
    }
}

fn strip_outer_parens(mut value: &str) -> &str {
    loop {
        let trimmed = value.trim();
        if !(trimmed.starts_with('(') && trimmed.ends_with(')')) {
            return trimmed;
        }
        let inner = &trimmed[1..trimmed.len() - 1];
        if parens_balanced(inner) {
            value = inner;
        } else {
            return trimmed;
        }
    }
}

fn parens_balanced(value: &str) -> bool {
    let mut depth = 0i32;
    let mut quote = None;
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(active) = quote {
            if ch == '\\' {
                chars.next();
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0 && quote.is_none()
}

fn split_top_level<'a>(expr: &'a str, operator: &str) -> Vec<&'a str> {
    let mut depth = 0i32;
    let mut quote = None;
    let mut start = 0usize;
    let mut parts = Vec::new();
    let mut chars = expr.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if let Some(active) = quote {
            if ch == '\\' {
                chars.next();
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {
                if depth == 0 && expr[index..].starts_with(operator) {
                    parts.push(&expr[start..index]);
                    start = index + operator.len();
                    for _ in 1..operator.len() {
                        chars.next();
                    }
                }
            }
        }
    }
    parts.push(&expr[start..]);
    parts
}

fn template_token_end(input: &str) -> usize {
    let mut end = 0usize;
    let mut chars = input.char_indices().peekable();
    while let Some(&(index, ch)) = chars.peek() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            end = index + ch.len_utf8();
            chars.next();
        } else if ch == '.' {
            let mut look = chars.clone();
            look.next();
            if look
                .peek()
                .is_some_and(|&(_, next)| next.is_ascii_alphanumeric() || next == '_')
            {
                end = index + ch.len_utf8();
                chars.next();
            } else {
                break;
            }
        } else {
            break;
        }
    }
    end
}

fn call_expression_len(input: &str) -> usize {
    let mut depth = 0i32;
    let mut quote = None;
    let mut end = 0usize;
    let mut chars = input.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        end = index + ch.len_utf8();
        if let Some(active) = quote {
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    end = next.0 + next.1.len_utf8();
                }
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth <= 0 {
                    return end;
                }
            }
            _ => {}
        }
    }
    end.max(1)
}

fn map_template_variable(name: &str) -> Option<&'static str> {
    Some(match name {
        "sel.path" => "@sel.path",
        "sel.dir" => "@sel.dir",
        "sel.name" => "@sel.name",
        "sel.title" => "@sel.name",
        "sel.file.ext" => "@sel.ext",
        "sel.file.name" => "@sel.name",
        "sel.file.title" => "@sel.stem",
        "sel.parent" => "@sel.parent",
        "sel.paths" => "@sel.paths",
        "sel.stem" => "@sel.stem",
        "sel.ext" => "@sel.ext",
        "sel.uri" => "@sel.uri",
        "sel.root" => "@sel.root",
        "sel.posix" => "@sel.posix",
        "sel.count" => "@sel.count",
        "clipboard" => "@clipboard",
        "sel.path_ps" => "@sel.path_ps",
        "sel.paths_ps" => "@sel.paths_ps",
        "sel.path_cmd" => "@sel.path_cmd",
        "sel.dir_ps" => "@sel.dir_ps",
        "sel.dir_cmd" => "@sel.dir_cmd",
        "sel.paths_lines" => "@sel.paths_lines",
        "sel.dirs_lines" => "@sel.dirs_lines",
        "sel.names_lines" => "@sel.names_lines",
        "sel.stems_lines" => "@sel.stems_lines",
        "sel.exts_lines" => "@sel.exts_lines",
        "sel.uris_lines" => "@sel.uris_lines",
        "sel.posix_lines" => "@sel.posix_lines",
        "sel.markdown_lines" => "@sel.markdown_lines",
        _ => return None,
    })
}

fn is_native_template_variable(original: &str, lower: &str) -> bool {
    (lower.starts_with("env.") && original.len() > 4)
        || matches!(
            lower,
            "sys.os" | "sys.arch" | "sys.is_64bit" | "process.name" | "window.class" | "time.now"
        )
}

fn clipboard_expression(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    for name in ["cmd.clip", "clip"] {
        if !lower.starts_with(name) {
            continue;
        }
        let rest = trimmed[name.len()..].trim_start();
        if rest.is_empty() && name == "cmd.clip" {
            return Some("");
        }
        if rest.starts_with('(') {
            let close = find_matching_paren(rest)?;
            if rest[close + 1..].trim().is_empty() {
                return Some(&rest[1..close]);
            }
        }
    }
    None
}

fn find_matching_paren(input: &str) -> Option<usize> {
    if !input.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    let mut quote = None;
    let mut chars = input.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if let Some(active) = quote {
            if ch == '\\' {
                chars.next();
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

fn strip_wrapping_quotes(value: &str) -> &str {
    for quote in ['\'', '"'] {
        if let Some(inner) = value.strip_prefix(quote)
            && let Some(inner) = inner.strip_suffix(quote)
        {
            return inner;
        }
    }
    value
}

fn split_first_word(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim_start();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        return Some((&rest[..end], &rest[end + 1..]));
    }
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    Some((&trimmed[..end], &trimmed[end..]))
}

fn extract_cmd_script(rest: &str) -> Option<(&str, bool)> {
    let mut current = rest.trim_start();
    loop {
        if current.is_empty() {
            return None;
        }
        let lower = current.to_ascii_lowercase();
        let is_switch_boundary = |len: usize| {
            current
                .get(len..)
                .is_none_or(|tail| tail.chars().next().is_none_or(char::is_whitespace))
        };
        if lower.starts_with("/c") && is_switch_boundary(2) {
            return Some((current[2..].trim_start(), false));
        }
        if lower.starts_with("/k") && is_switch_boundary(2) {
            return Some((current[2..].trim_start(), true));
        }
        if current.starts_with('/') {
            let end = current.find(char::is_whitespace).unwrap_or(current.len());
            current = current[end..].trim_start();
            continue;
        }
        return None;
    }
}

fn extract_powershell_script(rest: &str) -> Option<(&str, bool)> {
    let trimmed = rest.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    let keep_open = lower.contains("-noexit");
    let mut search = trimmed;
    loop {
        let (word, after) = split_first_word(search)?;
        let word_lower = word.to_ascii_lowercase();
        if matches!(word_lower.as_str(), "-command" | "-c" | "/command" | "/c") {
            return Some((after.trim_start(), keep_open));
        }
        if !word_lower.starts_with('-') && !word_lower.starts_with('/') {
            return Some((trimmed, keep_open));
        }
        search = after.trim_start();
        if search.is_empty() {
            return None;
        }
    }
}

fn has_unquoted_shell_operator(raw: &str) -> bool {
    let mut quote = None;
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(active) = quote {
            if ch == '\\' {
                chars.next();
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            '|' | '&' | ';' | '>' | '<' | '\n' | '\r' => return true,
            _ => {}
        }
    }
    false
}

fn starts_with_shell_builtin(raw: &str) -> bool {
    let Some((word, _)) = split_first_word(raw) else {
        return false;
    };
    matches!(
        word.to_ascii_lowercase().as_str(),
        "echo"
            | "dir"
            | "cd"
            | "chdir"
            | "copy"
            | "xcopy"
            | "robocopy"
            | "move"
            | "del"
            | "erase"
            | "ren"
            | "rename"
            | "mkdir"
            | "md"
            | "rmdir"
            | "rd"
            | "type"
            | "set"
            | "start"
            | "call"
            | "if"
            | "for"
            | "find"
            | "findstr"
            | "where"
            | "tasklist"
            | "taskkill"
            | "reg"
            | "sc"
            | "net"
            | "wmic"
            | "assoc"
            | "ftype"
            | "mklink"
            | "attrib"
            | "icacls"
            | "takeown"
            | "title"
            | "color"
            | "pause"
            | "exit"
            | "goto"
            | "shift"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AremConfig;
    use std::collections::HashSet;

    fn convert(source: &str) -> NssConversion {
        convert_nss_to_toml(source).expect("conversion should succeed")
    }

    fn codes(warnings: &[NssWarning]) -> Vec<&str> {
        warnings
            .iter()
            .map(|warning| warning.code.as_str())
            .collect()
    }

    #[test]
    fn converts_items_urls_clipboard_launch_and_shell_commands() {
        let conversion = convert(
            r#"
            item(title='Open site' cmd='https://example.com/@sel.file.name')
            item(title='Copy path' cmd='cmd.clip(@sel.path)')
            item(title='Edit' cmd='notepad.exe' args='@sel.path' type='file' ext='.txt|.md' pos='top' sep='after' image='edit')
            item(title='Terminal' cmd='wt.exe' args='-d @sel.dir' type='dir' image='terminal')
            item(title='Echo' cmd='echo hi > out.txt' type='back')
            item(title='PowerShell' cmd='powershell.exe -NoProfile -Command Write-Output @sel.name' type='file')
            item(title='Hidden' cmd='notepad.exe' vis='disable')
            "#,
        );
        assert_eq!(conversion.warnings, []);
        assert_eq!(
            conversion.items.len(),
            8,
            "one generated separator included"
        );
        let open = &conversion.items[0];
        assert_eq!(open.id, "nss-item-1");
        assert_eq!(
            open.action,
            Some(ItemAction::OpenUrl {
                url: "https://example.com/@sel.name".into()
            })
        );
        let copy = &conversion.items[1];
        assert_eq!(
            copy.action,
            Some(ItemAction::CopyText {
                template: "@sel.path".into()
            })
        );
        let edit = &conversion.items[2];
        assert_eq!(edit.id, "nss-item-3");
        assert_eq!(edit.position, MenuPosition::Top);
        assert_eq!(edit.icon.as_deref(), Some("edit"));
        assert_eq!(edit.condition.targets, [TargetKind::File]);
        assert_eq!(edit.condition.extensions, ["txt", "md"]);
        assert_eq!(
            edit.action,
            Some(ItemAction::Launch {
                program: "notepad.exe".into(),
                args: vec!["@sel.path".into()],
                working_dir: None,
                admin: false,
                hidden: false,
                for_each: false,
            })
        );
        let separator = &conversion.items[3];
        assert_eq!(separator.kind, RuleKind::Separator);
        assert_eq!(separator.condition, edit.condition);
        let terminal = &conversion.items[4];
        assert_eq!(terminal.id, "nss-item-4");
        assert_eq!(terminal.condition.targets, [TargetKind::Directory]);
        assert_eq!(terminal.icon.as_deref(), Some("terminal"));
        let echo = &conversion.items[5];
        assert_eq!(
            echo.action,
            Some(ItemAction::ShellCommand {
                script: "echo hi > out.txt".into(),
                shell: ShellKind::Cmd,
                keep_open: false,
                admin: false,
            })
        );
        assert_eq!(echo.condition.targets, [TargetKind::Background]);
        let ps = &conversion.items[6];
        assert_eq!(
            ps.action,
            Some(ItemAction::ShellCommand {
                script: "Write-Output @sel.name".into(),
                shell: ShellKind::PowerShell,
                keep_open: false,
                admin: false,
            })
        );
        let hidden = &conversion.items[7];
        assert!(!hidden.enabled);
    }

    #[test]
    fn converts_nested_menus_and_modify_remove_rules() {
        let conversion = convert(
            r#"
            menu(title='Tools' type='file|dir' pos='top' sep='before' image='wrench') {
                item(title='Inspect' cmd='notepad.exe' args='@sel.path')
                menu(title='More') {
                    item(title='Copy' cmd='cmd.clip(@sel.paths)')
                }
            }
            modify(find='Open with' title='Open using' image='folder')
            modify(where='sel.file.ext==".zip"' menu='Archives' type='file')
            modify(find='Properties' pos='top')
            modify(where='sel.file.ext==".log"' pos='bottom')
            remove(find='Share')
            remove(title='Give access to')
            "#,
        );
        assert_eq!(conversion.warnings, []);
        assert_eq!(conversion.items.len(), 2, "before separator + menu");
        let menu = &conversion.items[1];
        assert_eq!(menu.id, "nss-menu-1");
        assert_eq!(menu.kind, RuleKind::SubMenu);
        assert_eq!(menu.position, MenuPosition::Top);
        assert_eq!(
            menu.condition.targets,
            [TargetKind::File, TargetKind::Directory]
        );
        assert_eq!(menu.icon.as_deref(), Some("wrench"));
        assert_eq!(menu.children.len(), 2);
        let child_item = &menu.children[0];
        assert_eq!(child_item.id, "nss-item-1");
        assert_eq!(child_item.title, "Inspect");
        let nested = &menu.children[1];
        assert_eq!(nested.id, "nss-menu-2");
        assert_eq!(nested.title, "More");
        assert_eq!(nested.children[0].id, "nss-item-2");
        assert_eq!(
            nested.children[0].action,
            Some(ItemAction::CopyText {
                template: "@sel.paths".into()
            })
        );

        assert_eq!(conversion.native_rules.len(), 6);
        let rename = &conversion.native_rules[0];
        assert_eq!(rename.id, "nss-modify-1");
        assert_eq!(rename.find, ["Open with"]);
        assert_eq!(
            rename.operation,
            NativeOperation::Rename {
                new_title: "Open using".into(),
                new_icon: Some("folder".into()),
            }
        );
        let grouped = &conversion.native_rules[1];
        assert_eq!(grouped.id, "nss-modify-2");
        assert_eq!(grouped.condition.extensions, ["zip"]);
        assert_eq!(grouped.condition.targets, [TargetKind::File]);
        assert_eq!(
            grouped.operation,
            NativeOperation::MoveToSubmenu {
                submenu_title: "Archives".into(),
                submenu_icon: None,
            }
        );
        assert_eq!(
            conversion.native_rules[2].operation,
            NativeOperation::PromoteToTop
        );
        assert_eq!(
            conversion.native_rules[3].operation,
            NativeOperation::PinToBottom
        );
        assert_eq!(conversion.native_rules[4].id, "nss-remove-1");
        assert_eq!(conversion.native_rules[4].operation, NativeOperation::Hide);
        assert_eq!(conversion.native_rules[4].find, ["Share"]);
        assert_eq!(conversion.native_rules[5].id, "nss-remove-2");
        assert_eq!(
            conversion.native_rules[5].title.as_deref(),
            Some("Give access to")
        );
        assert_eq!(conversion.native_rules[5].operation, NativeOperation::Hide);
    }

    #[test]
    fn maps_nilesoft_variables_and_preserves_comments_inside_strings() {
        let conversion = convert(
            r#"
            // line comment item(title='Ignored' cmd='bad.exe')
            /* block comment
               menu(title='Ignored') { item(title='Bad' cmd='bad.exe') }
            */
            item(
                title='Paths // not a comment'
                cmd='notepad.exe'
                args='@sel.path "@sel.dir" @sel.name @sel.title @sel.file.ext @sel.file.name @sel.file.title @sel.parent @sel.paths'
            )
            item(title='http url' cmd='https://example.com//path')
            "#,
        );
        assert_eq!(conversion.warnings, []);
        let Some(ItemAction::Launch { args, .. }) = &conversion.items[0].action else {
            panic!("expected launch");
        };
        assert_eq!(
            args,
            &[
                "@sel.path",
                "@sel.dir",
                "@sel.name",
                "@sel.name",
                "@sel.ext",
                "@sel.name",
                "@sel.stem",
                "@sel.parent",
                "@sel.paths",
            ]
        );
        assert_eq!(conversion.items[0].title, "Paths // not a comment");
        assert_eq!(
            conversion.items[1].action,
            Some(ItemAction::OpenUrl {
                url: "https://example.com//path".into()
            })
        );
    }

    #[test]
    fn warns_about_unsupported_statements_properties_and_templates() {
        let conversion = convert(
            r#"
            import 'theme/solarized.nss'
            theme {
                name = 'Dark'
            }
            key(key='ctrl+shift+n' cmd='notepad.exe')
            item(title='Bad template' cmd='notepad.exe' args='@func(concat(@sel.path))')
            item(title='Unknown var' cmd='notepad.exe' args='@sel.file.size')
            item(title='Unmapped' cmd='foo.exe' args='@sel.path' dynamic='yes' where='sel.size > 10')
            modify(find='Old' title='New' key='ctrl+k')
            modify(find='No op' where='sel.file.ext==".txt"')
            "#,
        );
        let found = codes(&conversion.warnings);
        assert!(found.contains(&"unsupported_statement"), "{found:?}");
        assert!(found.contains(&"unsupported_template"), "{found:?}");
        assert!(found.contains(&"unsupported_property"), "{found:?}");
        assert!(found.contains(&"unsupported_where"), "{found:?}");
        assert!(found.contains(&"missing_operation"), "{found:?}");
        // The item with a complex @func expression is never fabricated.
        assert!(
            !conversion
                .items
                .iter()
                .any(|item| item.title == "Bad template")
        );
        assert!(
            !conversion
                .items
                .iter()
                .any(|item| item.title == "Unknown var")
        );
        // Unmapped properties and the complex where expression stay visible in
        // warnings with their original text and source line.
        let warning = conversion
            .warnings
            .iter()
            .find(|warning| warning.code == "unsupported_where")
            .unwrap();
        assert!(warning.message.contains("sel.size > 10"));
        assert!(warning.line > 0);
        let template = conversion
            .warnings
            .iter()
            .find(|warning| warning.code == "unsupported_template")
            .unwrap();
        assert!(template.message.contains("@func"));
        // Supported pieces are still converted with warning notes.
        let unmapped = conversion
            .items
            .iter()
            .find(|item| item.title == "Unmapped")
            .unwrap();
        assert_eq!(
            unmapped.action,
            Some(ItemAction::Launch {
                program: "foo.exe".into(),
                args: vec!["@sel.path".into()],
                working_dir: None,
                admin: false,
                hidden: false,
                for_each: false,
            })
        );
        assert_eq!(conversion.native_rules.len(), 1);
        assert_eq!(
            conversion.native_rules[0].operation,
            NativeOperation::Rename {
                new_title: "New".into(),
                new_icon: None,
            }
        );
    }

    #[test]
    fn extracts_simple_extension_checks_in_ext_where_and_find_forms() {
        let conversion = convert(
            r#"
            item(title='Ext' cmd='notepad.exe' ext='.TXT; *.md')
            item(title='Where' cmd='notepad.exe' where='(sel.file.ext == ".log" || file.ext==".txt")')
            item(title='Find' cmd='notepad.exe' find='*.json')
            item(title='Bad' cmd='notepad.exe' ext='sel.file.ext==".txt" && sel.size > 1')
            modify(where='sel.file.ext == ".zip"' title='Archive')
            "#,
        );
        assert_eq!(conversion.items[0].condition.extensions, ["txt", "md"]);
        assert_eq!(conversion.items[1].condition.extensions, ["log", "txt"]);
        assert_eq!(conversion.items[2].condition.extensions, ["json"]);
        // Unsupported ext filter is warned and does not create a fabricated
        // extension restriction.
        assert!(conversion.items[3].condition.extensions.is_empty());
        assert_eq!(conversion.native_rules[0].condition.extensions, ["zip"]);
        assert!(
            conversion
                .warnings
                .iter()
                .any(|warning| warning.code == "unsupported_extension_filter"
                    && warning.message.contains("sel.size > 1"))
        );
    }

    #[test]
    fn converts_common_property_variants_and_warns_about_complex_icons() {
        let conversion = convert(
            r#"
            item(title='Multi' cmd='notepad.exe' type='file' mode='multi_unique' where='sel.file.ext==".txt"' pos='bottom' sep='before' vis='hidden' image='shell32.dll,3')
            item(title='Folder' cmd='notepad.exe' type='dir' mode='single' icon='folder' vis='remove' sep='after')
            menu(title='Top' type='desktop' pos='bottom' sep='both' vis='disable') {
                item(title='Child' cmd='echo hi')
            }
            modify(find='Old' sep='both' type='file' mode='multiple')
            "#,
        );
        assert_eq!(codes(&conversion.warnings), ["unsupported_icon"]);
        assert!(conversion.warnings[0].message.contains("shell32.dll,3"));
        let multi = &conversion.items[1];
        assert_eq!(multi.title, "Multi");
        assert_eq!(multi.position, MenuPosition::Bottom);
        assert_eq!(multi.condition.targets, [TargetKind::File]);
        assert_eq!(multi.condition.selection, SelectionMode::SameExtension);
        assert_eq!(multi.condition.extensions, ["txt"]);
        assert!(!multi.enabled);
        assert_eq!(multi.icon, None);
        assert_eq!(conversion.items[0].kind, RuleKind::Separator);

        let folder = &conversion.items[2];
        assert_eq!(folder.id, "nss-item-2");
        assert_eq!(folder.condition.targets, [TargetKind::Directory]);
        assert_eq!(folder.icon.as_deref(), Some("folder"));
        assert!(!folder.enabled);
        assert_eq!(conversion.items[3].kind, RuleKind::Separator);

        assert_eq!(conversion.items[4].kind, RuleKind::Separator);
        let menu = &conversion.items[5];
        assert_eq!(menu.kind, RuleKind::SubMenu);
        assert_eq!(menu.condition.targets, [TargetKind::Desktop]);
        assert_eq!(menu.position, MenuPosition::Bottom);
        assert!(!menu.enabled);
        assert_eq!(menu.children.len(), 1);
        assert_eq!(menu.children[0].title, "Child");
        assert_eq!(conversion.items[6].kind, RuleKind::Separator);

        let rule = &conversion.native_rules[0];
        assert_eq!(rule.id, "nss-modify-1");
        assert_eq!(rule.find, ["Old"]);
        assert_eq!(rule.condition.targets, [TargetKind::File]);
        assert_eq!(rule.condition.selection, SelectionMode::Multiple);
        assert_eq!(
            rule.operation,
            NativeOperation::AddSeparator {
                position: SeparatorPosition::Both
            }
        );
    }

    #[test]
    fn enforces_bounds_for_size_depth_and_rule_count() {
        let oversized = "a".repeat(MAX_INPUT_BYTES + 1);
        assert!(matches!(
            convert_nss_to_toml(&oversized),
            Err(NssConvertError::TooLarge { .. })
        ));

        let mut nested = String::new();
        for _ in 0..=MAX_NESTING_DEPTH {
            nested.push_str("menu(title='x'){");
        }
        nested.push_str("item(title='a' cmd='notepad.exe')");
        for _ in 0..=MAX_NESTING_DEPTH {
            nested.push('}');
        }
        assert!(matches!(
            convert_nss_to_toml(&nested),
            Err(NssConvertError::NestingTooDeep { .. })
        ));

        let mut many = String::new();
        for index in 0..=MAX_CONVERTED_RULES {
            many.push_str(&format!("item(title='i{index}' cmd='notepad.exe')\n"));
        }
        assert!(matches!(
            convert_nss_to_toml(&many),
            Err(NssConvertError::TooManyRules { .. })
        ));
    }

    #[test]
    fn rejects_malformed_input_but_ignores_unknown_directives() {
        assert!(matches!(
            convert_nss_to_toml("/* unterminated"),
            Err(NssConvertError::Malformed { .. })
        ));
        assert!(matches!(
            convert_nss_to_toml("item(title='unterminated)"),
            Err(NssConvertError::Malformed { .. })
        ));
        assert!(matches!(
            convert_nss_to_toml("item(title='x' cmd='x'"),
            Err(NssConvertError::Malformed { .. })
        ));
        let conversion = convert("settings { theme='dark' }\n");
        assert!(conversion.items.is_empty());
        assert!(conversion.native_rules.is_empty());
        assert_eq!(conversion.warnings.len(), 1);
        assert_eq!(conversion.warnings[0].code, "unsupported_statement");
    }

    #[test]
    fn emits_valid_unique_ids_and_round_trips_through_arem_config() {
        let conversion = convert(
            r#"
            item(title='A' cmd='notepad.exe' sep='both')
            menu(title='M' sep='after') {
                item(title='B' cmd='cmd.clip(@sel.path)')
                menu(title='N') { item(title='C' cmd='https://example.com') }
            }
            modify(find='Open' title='Opened')
            remove(find='Share')
            "#,
        );
        assert_eq!(conversion.warnings, []);
        let mut ids = HashSet::new();
        fn collect(items: &[MenuItemRule], ids: &mut HashSet<String>) {
            for item in items {
                assert!(ids.insert(item.id.clone()), "duplicate id {}", item.id);
                assert!(
                    item.id
                        .chars()
                        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
                );
                collect(&item.children, ids);
            }
        }
        collect(&conversion.items, &mut ids);
        for rule in &conversion.native_rules {
            assert!(ids.insert(rule.id.clone()), "duplicate id {}", rule.id);
        }
        let parsed = AremConfig::from_toml_str(&conversion.toml).unwrap();
        assert_eq!(parsed.items, conversion.items);
        assert_eq!(parsed.native_rules, conversion.native_rules);
        // Arem's strict rule validation accepts every generated condition/action.
        for item in &conversion.items {
            if let Some(action) = &item.action {
                action.validate_creation().unwrap();
            }
        }
        for rule in &conversion.native_rules {
            validate_native_find(&rule.find).unwrap();
        }
    }
}
