//! Functions share the predicate parser, including argument types and depth limits.
use super::{
    EvalError, Kind, Parser, Spanned, Token, Value, compare, extension, metadata, selected_path,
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
