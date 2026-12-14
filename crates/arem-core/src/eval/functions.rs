//! Functions share the predicate parser, including argument types and depth limits.
use super::{
    EvalError, Kind, Parser, Spanned, Token, Value, compare, extension, metadata, paths, patterns,
    selected_path, stem,
};

/// Find the matching ')' in a template, ignoring parentheses in quoted strings.
pub(super) fn split_expression(input: &str) -> Option<(&str, &str)> {
    let mut chars = input.char_indices();
    let mut depth = 0;
    let mut quote = None;
    while let Some((index, ch)) = chars.next() {
        if let Some(end) = quote {
            if ch == '\\' {
                chars.next()?;
            } else if ch == end {
                quote = None;
            }
        } else {
            match ch {
                '\'' | '"' => quote = Some(ch),
                '(' => depth += 1,
                ')' if depth == 0 => return Some((&input[..index], &input[index + 1..])),
                ')' => depth -= 1,
                _ => {}
            }
        }
    }
    None
}

impl Parser<'_, '_> {
    fn expect(&mut self, token: Token<'_>, message: &'static str) -> Result<(), EvalError> {
        if self.next.kind != token {
            return Err(EvalError::new(self.next.offset, message));
        }
        self.advance()?;
        Ok(())
    }

    pub(super) fn call(
        &mut self,
        name: &str,
        offset: usize,
        depth: usize,
    ) -> Result<Value, EvalError> {
        self.expect(Token::Open, "expected '('")?;
        let error = || EvalError::new(offset, format!("invalid arguments to {name}"));
        let first = self.parse_or(depth)?;
        let active = self.active;
        let value = match name {
            "if" => {
                let condition = first.boolean(offset)?;
                self.expect(Token::Comma, "expected ','")?;
                self.active = active && condition == Some(true);
                let yes = self.parse_or(depth)?;
                self.expect(Token::Comma, "expected ','")?;
                self.active = active && condition == Some(false);
                let no = self.parse_or(depth)?;
                if yes.kind() != no.kind() {
                    return Err(error());
                }
                match condition {
                    Some(true) => yes,
                    Some(false) => no,
                    None => Value::Missing(yes.kind()),
                }
            }
            "coalesce" => {
                self.expect(Token::Comma, "expected ','")?;
                self.active = active && matches!(first, Value::Missing(_));
                let fallback = self.parse_or(depth)?;
                if first.kind() != fallback.kind() {
                    return Err(error());
                }
                if matches!(first, Value::Missing(_)) {
                    fallback
                } else {
                    first
                }
            }
            "defined" => Value::Bool(!matches!(first, Value::Missing(_))),
            "menu.has_verb" if first.kind() == Kind::Text => match first {
                Value::Text(key) if active => {
                    Value::Bool(self.evaluation.ctx.native_items.iter().any(|item| {
                        !item.is_separator
                            && item
                                .effective_verb()
                                .is_some_and(|v| v.eq_ignore_ascii_case(&key))
                    }))
                }
                _ => Value::Missing(Kind::Bool),
            },
            "sel.item" if first.kind() == Kind::Integer => match first {
                Value::Integer(index) if active => usize::try_from(index)
                    .ok()
                    .and_then(|i| self.evaluation.ctx.paths.get(i))
                    .cloned()
                    .map_or(Value::Missing(Kind::Text), Value::Text),
                _ => Value::Missing(Kind::Text),
            },
            "regex.match" | "regex.find" if first.kind() == Kind::Text => {
                self.expect(Token::Comma, "expected ','")?;
                // Do not compile a pattern controlled by a file name or captured menu text.
                let literal = self.advance()?;
                let Token::Literal(Value::Text(pattern)) = literal.kind else {
                    return Err(EvalError::new(
                        literal.offset,
                        "expected a literal regex pattern",
                    ));
                };
                patterns::evaluate(name, first, &pattern, literal.offset, active)?
            }
            "path.join" if first.kind() == Kind::Text => {
                self.expect(Token::Comma, "expected ','")?;
                let second = self.parse_or(depth)?;
                if second.kind() != Kind::Text {
                    return Err(error());
                }
                match (first, second) {
                    (Value::Text(base), Value::Text(child)) if active => {
                        paths::join(&base, &child).map_or(Value::Missing(Kind::Text), Value::Text)
                    }
                    _ => Value::Missing(Kind::Text),
                }
            }
            "process.is" | "window.is" if first.kind() == Kind::Text => {
                let property = if name == "process.is" {
                    "process.name"
                } else {
                    "window.class"
                };
                match (self.evaluation.host_property(property), first) {
                    (Some(Value::Text(host)), Value::Text(wanted)) => {
                        Value::Bool(host.eq_ignore_ascii_case(&wanted))
                    }
                    _ => Value::Missing(Kind::Bool),
                }
            }
            "path.is_unc" | "path.is_absolute" if first.kind() == Kind::Text => match first {
                Value::Text(path) => Value::Bool(if name == "path.is_unc" {
                    paths::unc_root(&path).is_some()
                } else {
                    paths::path_root(&path).is_some()
                }),
                _ => Value::Missing(Kind::Bool),
            },
            "path.name" | "path.stem" | "path.ext" | "path.parent" | "path.root" | "path.uri"
            | "path.posix" | "trim"
                if first.kind() == Kind::Text =>
            {
                match first {
                    Value::Text(path) if active => match name {
                        "path.name" => Value::Text(paths::file_name(&path).into()),
                        "path.stem" => Value::Text(stem(&path).into()),
                        "path.ext" => Value::Text(extension(&path).into()),
                        "path.parent" => paths::path_directory(&path)
                            .map_or(Value::Missing(Kind::Text), |s| Value::Text(s.into())),
                        "path.root" => paths::path_root(&path)
                            .map_or(Value::Missing(Kind::Text), |s| Value::Text(s.into())),
                        "path.posix" => Value::Text(path.replace('\\', "/")),
                        "path.uri" if paths::path_root(&path).is_some() => {
                            Value::Text(paths::file_uri(&path))
                        }
                        "trim" => Value::Text(path.trim().into()),
                        _ => Value::Missing(Kind::Text),
                    },
                    _ => Value::Missing(Kind::Text),
                }
            }
            "contains" | "starts_with" | "ends_with" => {
                self.expect(Token::Comma, "expected ','")?;
                let second = self.parse_or(depth)?;
                let kind = match name {
                    "contains" => Token::Contains,
                    "starts_with" => Token::StartsWith,
                    _ => Token::EndsWith,
                };
                compare(first, second, Spanned { kind, offset })?
            }
            "file.exists" | "file.is_file" | "file.is_dir" | "dir.exists"
                if first.kind() == Kind::Text =>
            {
                match first {
                    Value::Text(path) if active => {
                        let facts = self.evaluation.file_facts(&path);
                        let flag = match name {
                            "file.is_file" => facts.is_file,
                            "file.is_dir" => facts.is_dir,
                            _ => facts.exists,
                        };
                        flag.map_or(Value::Missing(Kind::Bool), Value::Bool)
                    }
                    _ => Value::Missing(Kind::Bool),
                }
            }
            "file.size" if first.kind() == Kind::Text => match first {
                Value::Text(path) if active => self
                    .evaluation
                    .file_facts(&path)
                    .size
                    .map_or(Value::Missing(Kind::Integer), Value::Integer),
                _ => Value::Missing(Kind::Integer),
            },
            "dir.is_empty" if first.kind() == Kind::Text => match first {
                Value::Text(path) if active => self
                    .evaluation
                    .directory_empty(&path)
                    .0
                    .map_or(Value::Missing(Kind::Bool), Value::Bool),
                _ => Value::Missing(Kind::Bool),
            },
            "probe.reason" if first.kind() == Kind::Text => match first {
                // Always a concrete code: it never reports a missing value.
                Value::Text(path) if active => {
                    Value::Text(self.evaluation.file_facts(&path).reason.code().into())
                }
                _ => Value::Missing(Kind::Text),
            },
            "lower" | "upper" | "has_ext" if first.kind() == Kind::Text => match first {
                Value::Text(s) if name == "has_ext" => {
                    let actual = extension(selected_path(self.evaluation.ctx));
                    Value::Bool(
                        !actual.is_empty()
                            && actual.to_lowercase() == s.trim_start_matches('.').to_lowercase(),
                    )
                }
                Value::Text(s) if name == "lower" => Value::Text(s.to_lowercase()),
                Value::Text(s) => Value::Text(s.to_uppercase()),
                _ if name == "has_ext" => Value::Missing(Kind::Bool),
                _ => Value::Missing(Kind::Text),
            },
            "age_seconds" | "local_time" if first.kind() == Kind::Integer => match first {
                Value::Integer(seconds) if name == "age_seconds" => self
                    .evaluation
                    .now()
                    .checked_sub(seconds)
                    .map_or(Value::Missing(Kind::Integer), Value::Integer),
                Value::Integer(seconds) => {
                    metadata::local_time(seconds).map_or(Value::Missing(Kind::Text), Value::Text)
                }
                _ if name == "age_seconds" => Value::Missing(Kind::Integer),
                _ => Value::Missing(Kind::Text),
            },
            _ => return Err(error()),
        };
        self.active = active;
        self.expect(Token::Close, "expected ')'")?;
        Ok(value)
    }
}
