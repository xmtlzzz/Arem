//! Only cache configuration literals. Never retain file names or captured values.
use super::{EvalError, Kind, Value};
use regex::{Regex, RegexBuilder};
use std::cell::RefCell;
use std::collections::VecDeque;

const MAX_PATTERNS: usize = 16;
const MAX_PATTERN_BYTES: usize = 512;
const MAX_INPUT_BYTES: usize = 16 * 1024;

thread_local! {
    static CACHE: RefCell<VecDeque<(String, Option<Regex>)>> = const { RefCell::new(VecDeque::new()) };
}

pub(super) fn evaluate(
    name: &str,
    input: Value,
    pattern: &str,
    offset: usize,
    active: bool,
) -> Result<Value, EvalError> {
    if pattern.len() > MAX_PATTERN_BYTES {
        return Err(EvalError::new(offset, "regex pattern exceeds 512 bytes"));
    }
    CACHE.with_borrow_mut(|cache| {
        let index = cache
            .iter()
            .position(|(key, _)| key == pattern)
            .unwrap_or_else(|| {
                if cache.len() == MAX_PATTERNS {
                    cache.pop_front();
                }
                let compiled = RegexBuilder::new(pattern)
                    .nest_limit(32)
                    .size_limit(128 * 1024)
                    .dfa_size_limit(128 * 1024)
                    .build()
                    .ok();
                cache.push_back((pattern.to_owned(), compiled));
                cache.len() - 1
            });
        let regex = cache[index]
            .1
            .as_ref()
            .ok_or_else(|| EvalError::new(offset, "invalid or overly complex regex pattern"))?;
        let missing = Value::Missing(if name == "regex.match" {
            Kind::Bool
        } else {
            Kind::Text
        });
        let Value::Text(text) = input else {
            return Ok(missing);
        };
        if !active || text.len() > MAX_INPUT_BYTES {
            return Ok(missing);
        }
        Ok(if name == "regex.match" {
            Value::Bool(regex.is_match(&text))
        } else {
            regex
                .find(&text)
                .map_or(missing, |m| Value::Text(m.as_str().into()))
        })
    })
}
