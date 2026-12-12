//! Whole-title globs for native rows. Compile once per active rule and
//! snapshot, with the same normalization as the existing exact selector.

use crate::context::native_title_key;

/// An empty list disables the filter. Nonempty lists must have at least one
/// inclusion, at most 64 patterns and at most 4096 UTF-8 bytes in total.
pub fn validate_native_find(patterns: &[String]) -> Result<(), &'static str> {
    TitleFilter::compile(patterns).map(|_| ())
}

pub(super) struct TitleFilter(Vec<Pattern>);

struct Pattern {
    exclude: bool,
    tokens: Vec<Token>,
}

enum Token {
    Star,
    One,
    Literal(char),
}

impl TitleFilter {
    pub(super) fn compile(patterns: &[String]) -> Result<Self, &'static str> {
        if patterns.len() > 64 {
            return Err("find accepts at most 64 patterns");
        }
        if patterns.iter().map(String::len).sum::<usize>() > 4096 {
            return Err("find accepts at most 4096 UTF-8 bytes in total");
        }
        let mut compiled = Vec::with_capacity(patterns.len());
        for pattern in patterns {
            let pattern = pattern.trim();
            let excluded = pattern.strip_prefix('!');
            let key = native_title_key(excluded.unwrap_or(pattern));
            if key.is_empty() {
                return Err("find patterns must not be empty after normalization");
            }
            let mut tokens = Vec::new();
            let mut chars = key.chars().peekable();
            while let Some(ch) = chars.next() {
                tokens.push(match ch {
                    '*' if matches!(tokens.last(), Some(Token::Star)) => continue,
                    '*' => Token::Star,
                    '?' => Token::One,
                    '\\' => Token::Literal(
                        chars
                            .next_if(|c| matches!(c, '*' | '?' | '!' | '\\'))
                            .unwrap_or('\\'),
                    ),
                    _ => Token::Literal(ch),
                });
            }
            compiled.push(Pattern {
                exclude: excluded.is_some(),
                tokens,
            });
        }
        if !compiled.is_empty() && compiled.iter().all(|p| p.exclude) {
            return Err("find requires at least one positive pattern");
        }
        Ok(Self(compiled))
    }

    pub(super) fn matches(&self, key: &str) -> bool {
        // Bound retries across the entire list. Never skip an exclusion on
        // budget exhaustion, even when an earlier positive already matched.
        let mut budget = 65_536;
        let mut included = false;
        for pattern in &self.0 {
            if included && !pattern.exclude {
                continue;
            }
            match pattern.matches(key, &mut budget) {
                None => return false,
                Some(true) if pattern.exclude => return false,
                Some(true) => included = true,
                Some(false) => {}
            }
        }
        included
    }
}

impl Pattern {
    fn matches(&self, mut text: &str, budget: &mut usize) -> Option<bool> {
        // Only the most recent star needs to absorb another character.
        // Earlier stars already allowed the earliest possible prefix match.
        let mut tokens = self.tokens.as_slice();
        let mut retry = None;
        while let Some(ch) = text.chars().next() {
            *budget = budget.checked_sub(1)?;
            if let Some(Token::Star) = tokens.first() {
                tokens = &tokens[1..];
                if tokens.is_empty() {
                    return Some(true);
                }
                retry = Some((tokens, text));
            } else if matches!(tokens.first(), Some(Token::One))
                || matches!(tokens.first(), Some(Token::Literal(c)) if *c == ch)
            {
                tokens = &tokens[1..];
                text = &text[ch.len_utf8()..];
            } else {
                let Some((suffix, start)) = retry else {
                    return Some(false);
                };
                tokens = suffix;
                text = &start[start.chars().next()?.len_utf8()..];
                retry = Some((tokens, text));
            }
        }
        Some(matches!(tokens, [] | [Token::Star]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_are_anchored_and_match_unicode_and_escaped_literals() {
        for (pattern, key, expected) in [
            ("复制?", "复制🦀", true),
            ("复制?", "复制", false),
            ("复制?", "复制文件", false),
            ("*a**b?c*", "🦀aaabcbdc", true),
            ("*aba", "ababa", true),
            ("*abc", "abcd", false),
            ("a*b", "ab", true),
            ("a*b", "xab", false),
            ("[a-z]+", "abc", false),
            (r"\!A\*\?\\", r"!a*?\", true),
            (r"\!A\*\?\\", r"!abc\", false),
            (r"c:\tools\", r"c:\tools\", true),
        ] {
            let filter = TitleFilter::compile(&[pattern.into()]).unwrap();
            assert_eq!(filter.matches(key), expected, "{pattern} vs {key}");
        }
    }

    #[test]
    fn invalid_lists_and_expensive_exclusions_fail_closed() {
        assert!(validate_native_find(&[]).is_ok());
        assert!(validate_native_find(&vec!["a".repeat(64); 64]).is_ok());
        for invalid in [
            vec!["!ignore".into()],
            vec!["*".into(), "!".into()],
            vec!["*".into(), " … ".into()],
            vec!["*".into(); 65],
            vec!["界".repeat(1366)],
        ] {
            assert!(validate_native_find(&invalid).is_err());
        }
        let filter =
            TitleFilter::compile(&["*".into(), format!("!*{}b", "a".repeat(512))]).unwrap();
        assert!(!filter.matches(&"a".repeat(4096)));
        assert!(filter.matches("short"));
    }
}
