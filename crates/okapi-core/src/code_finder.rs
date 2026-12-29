use std::borrow::Cow;
use std::ops::Range;

use crate::{Code, Params, Pattern, PatternError, TextFragment};

/// The type of a code found by a rule.
pub const FOUND_CODE_TYPE: &str = "regxph";

/// Turns text matching any of a list of rules into inline codes.
#[derive(Debug, Clone)]
pub struct CodeFinder {
    pattern: Option<Pattern>,
    /// For texts with line ends other than a line feed, if they make a difference.
    any_line: Option<Pattern>,
}

impl CodeFinder {
    pub fn new<S: AsRef<str>>(rules: &[S]) -> Result<Self, PatternError> {
        let rules: Vec<_> = rules
            .iter()
            .map(|rule| format!("({})", rule.as_ref()))
            .collect();
        if rules.is_empty() {
            return Ok(Self {
                pattern: None,
                any_line: None,
            });
        }
        let rules = rules.join("|");
        Ok(Self {
            pattern: Some(Pattern::multiline(&rules)?),
            any_line: Pattern::any_line(&rules)?,
        })
    }

    /// The pattern for a text.
    fn pattern_for(&self, text: &str) -> Option<&Pattern> {
        let is_line_end = |c| matches!(c, '\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
        let any_line = self.any_line.as_ref();
        let any_line = any_line.filter(|_| text.contains(is_line_end));
        any_line.or(self.pattern.as_ref())
    }

    /// Reads the list of rules in a configuration. `prefix` is what its keys have in
    /// front, such as `codeFinderRules.`.
    pub fn rules_from_params(params: &Params, prefix: &str) -> Vec<String> {
        params.list(&format!("{prefix}count"), &format!("{prefix}rule"))
    }

    /// Whether there is anything to find.
    pub fn is_empty(&self) -> bool {
        self.pattern.is_none()
    }

    /// Everything in `text` that should be a code.
    pub fn matches(&self, text: &str) -> impl Iterator<Item = Range<usize>> {
        let pattern = self.pattern_for(text).into_iter();
        pattern.flat_map(move |pattern| matches(pattern, text))
    }

    /// Moves every match out of the text and into a code, numbering all codes anew.
    ///
    /// `encode` turns matched text into the document's own format. A code that
    /// already sits inside a match becomes part of the new code.
    pub fn apply<'a>(
        &self,
        fragment: TextFragment<'a>,
        encode: impl Fn(&str) -> String,
    ) -> TextFragment<'a> {
        let Some(pattern) = self.pattern_for(&fragment.text) else {
            return fragment;
        };
        let TextFragment {
            text,
            codes: existing,
        } = &fragment;
        let mut existing = existing.iter().cloned().peekable();
        let mut plain = String::new();
        let mut codes: Vec<Code<'a>> = Vec::new();
        let mut copied = 0;
        let mut changed = false;
        for found in matches(pattern, text) {
            changed = true;
            while let Some(code) = existing.next_if(|code| code.offset <= found.start) {
                codes.push(Code {
                    offset: plain.len() + code.offset - copied,
                    ..code
                });
            }
            plain.push_str(&text[copied..found.start]);
            let mut data = String::new();
            let mut encoded = found.start;
            while let Some(code) = existing.next_if(|code| code.offset < found.end) {
                data.push_str(&encode(&text[encoded..code.offset]));
                data.push_str(&code.data);
                encoded = code.offset;
            }
            data.push_str(&encode(&text[encoded..found.end]));
            codes.push(Code::placeholder(plain.len(), FOUND_CODE_TYPE, data));
            copied = found.end;
        }
        if !changed {
            return fragment;
        }
        for code in existing {
            codes.push(Code {
                offset: plain.len() + code.offset - copied,
                ..code
            });
        }
        plain.push_str(&text[copied..]);
        for (id, code) in (1..).zip(&mut codes) {
            code.id = id;
        }
        TextFragment {
            text: Cow::Owned(plain),
            codes,
        }
    }
}

/// Matches one after the other, leaving out empty ones, which protect nothing.
fn matches(pattern: &Pattern, text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut position = 0;
    std::iter::from_fn(move || {
        loop {
            let found = pattern.find_at(text, position)?;
            if !found.is_empty() {
                position = found.end;
                return Some(found);
            }
            // Step over one character so the search ends.
            position = found.end + text[found.end..].chars().next()?.len_utf8();
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_become_numbered_placeholders() {
        let finder = CodeFinder::new(&["<[^>]+>", r"\{\d\}"]).unwrap();
        let fragment = finder.apply(TextFragment::plain("a <b>{0}</b> z"), str::to_uppercase);
        assert_eq!(fragment.text, "a  z");
        let codes: Vec<_> = fragment
            .codes
            .iter()
            .map(|c| (c.offset, c.id, c.data.as_ref()))
            .collect();
        assert_eq!(codes, [(2, 1, "<B>"), (2, 2, "{0}"), (2, 3, "</B>")]);
    }

    #[test]
    fn empty_matches_are_not_codes() {
        let finder = CodeFinder::new(&["x*"]).unwrap();
        let fragment = finder.apply(TextFragment::plain("żxxż"), str::to_owned);
        assert_eq!(fragment.text, "żż");
        assert_eq!(fragment.codes.len(), 1);
    }

    #[test]
    fn existing_codes_keep_their_place_or_join_the_match() {
        let code = |offset, id, data| Code {
            id,
            ..Code::placeholder(offset, "x", data)
        };
        let fragment = TextFragment {
            text: "ab<i>cd".into(),
            codes: vec![code(1, 1, "[1]"), code(4, 2, "[2]"), code(6, 3, "[3]")],
        };
        let fragment = CodeFinder::new(&["<i>"])
            .unwrap()
            .apply(fragment, str::to_owned);
        assert_eq!(fragment.text, "abcd");
        let codes: Vec<_> = fragment
            .codes
            .iter()
            .map(|c| (c.offset, c.id, c.data.as_ref()))
            .collect();
        assert_eq!(codes, [(1, 1, "[1]"), (2, 2, "<i[2]>"), (3, 3, "[3]")]);
    }
}
