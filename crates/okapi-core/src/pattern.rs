use std::fmt;

/// A regular expression from an Okapi configuration, written for Java.
///
/// Java's `\d`, `\w`, `\s` and `\b` are ASCII-only and its `.` stops at more line
/// ends, so patterns are translated first. Lookaround and back-references work,
/// but take the slower engine. One thing differs: Java counts a combining mark after a letter
/// as part of the word, so that `\b` does not match between the two.
#[derive(Debug, Clone)]
pub struct Pattern(Engine);

#[derive(Debug, Clone)]
enum Engine {
    Linear(regex::Regex),
    Backtracking(fancy_regex::Regex),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternError {
    pattern: String,
    message: String,
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid regular expression '{}': {}",
            self.pattern, self.message
        )
    }
}

impl std::error::Error for PatternError {}

impl Pattern {
    /// A pattern that may match anywhere, like Java's `Matcher.find`.
    pub fn find(java: &str) -> Result<Self, PatternError> {
        Self::compile(java, "", "")
    }

    /// A pattern that must match the whole text, like Java's `Matcher.matches`.
    pub fn whole(java: &str) -> Result<Self, PatternError> {
        Self::compile(java, r"\A(?:", r")\z")
    }

    /// Like [`Pattern::find`] with Java's `MULTILINE` flag, for texts whose only line ends are
    /// line feeds.
    pub fn multiline(java: &str) -> Result<Self, PatternError> {
        Self::compile(java, "(?m:", ")")
    }

    /// Like [`Pattern::multiline`] for texts with any line ends that Java knows. This takes
    /// the slower engine. There is none if `^` and `$` are not in the pattern, so that it makes
    /// no difference.
    pub fn any_line(java: &str) -> Result<Option<Self>, PatternError> {
        let mut has_anchors = false;
        let pattern = translate(java, WORD_EDGE, |anchor| {
            has_anchors = true;
            match anchor {
                '^' => r"(?:\A|(?:(?<=[\n\x{85}\x{2028}\x{2029}])|(?<=\r)(?!\n))(?!\z))",
                _ => r"(?:\z|(?=[\r\x{85}\x{2028}\x{2029}])|(?<!\r)(?=\n))",
            }
        });
        match has_anchors {
            true => Self::backtracking(java, &pattern).map(Some),
            false => Ok(None),
        }
    }

    fn compile(java: &str, before: &str, after: &str) -> Result<Self, PatternError> {
        let anchor = |anchor| if anchor == '^' { "^" } else { "$" };
        let translated = |edge| format!("{before}{}{after}", translate(java, edge, anchor));
        if let Ok(regex) = regex::Regex::new(&translated(r"(?-u:\b)")) {
            return Ok(Self(Engine::Linear(regex)));
        }
        Self::backtracking(java, &translated(WORD_EDGE))
    }

    fn backtracking(java: &str, translated: &str) -> Result<Self, PatternError> {
        fancy_regex::Regex::new(translated)
            .map(|regex| Self(Engine::Backtracking(regex)))
            .map_err(|error| PatternError {
                pattern: java.to_owned(),
                message: error.to_string(),
            })
    }

    pub fn is_match(&self, text: &str) -> bool {
        self.find_at(text, 0).is_some()
    }

    /// The first match starting at or after `start`.
    ///
    /// A pattern too expensive for the backtracking engine counts as no match.
    pub fn find_at(&self, text: &str, start: usize) -> Option<std::ops::Range<usize>> {
        match &self.0 {
            Engine::Linear(regex) => regex.find_at(text, start).map(|m| m.range()),
            Engine::Backtracking(regex) => regex
                .find_from_pos(text, start)
                .ok()
                .flatten()
                .map(|m| m.range()),
        }
    }
}

/// Java's `\b` for the slower engine.
const WORD_EDGE: &str = "(?:(?<=[0-9A-Za-z_])(?![0-9A-Za-z_])|(?<![0-9A-Za-z_])(?=[0-9A-Za-z_]))";

/// `anchor` says what to write for `^` and `$`.
fn translate(java: &str, boundary: &str, mut anchor: impl FnMut(char) -> &'static str) -> String {
    let mut output = String::with_capacity(java.len());
    let mut class_depth = 0usize;
    // Whether `.` matches line ends, in each open group.
    let mut dot_all = vec![false];
    let mut chars = java.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('Q') => {
                    let rest = chars.as_str();
                    let (literal, after) = rest.split_once("\\E").unwrap_or((rest, ""));
                    output.push_str(&regex::escape(literal));
                    chars = after.chars();
                }
                Some('d') => output.push_str("[0-9]"),
                Some('D') => output.push_str("[^0-9]"),
                Some('w') => output.push_str("[0-9A-Za-z_]"),
                Some('W') => output.push_str("[^0-9A-Za-z_]"),
                Some('s') => output.push_str(r"[ \t\n\x0B\f\r]"),
                Some('S') => output.push_str(r"[^ \t\n\x0B\f\r]"),
                Some('b') if class_depth == 0 => output.push_str(boundary),
                Some(escaped) => output.extend(['\\', escaped]),
                None => output.push('\\'),
            },
            '(' if class_depth == 0 => {
                output.push(c);
                let outside = dot_all.last().copied().unwrap_or_default();
                match flags(chars.as_str()) {
                    // `(?s)` holds until the end of the group around it.
                    Some((dot, false)) => {
                        dot_all.pop();
                        dot_all.extend([dot.unwrap_or(outside); 2]);
                    }
                    Some((dot, true)) => dot_all.push(dot.unwrap_or(outside)),
                    None => dot_all.push(outside),
                }
            }
            ')' if class_depth == 0 => {
                output.push(c);
                if dot_all.len() > 1 {
                    dot_all.pop();
                }
            }
            '^' | '$' if class_depth == 0 => output.push_str(anchor(c)),
            '.' if class_depth == 0 && dot_all.last() == Some(&true) => {
                output.push_str("(?s:.)");
            }
            '.' if class_depth == 0 => output.push_str(r"[^\n\r\x{85}\x{2028}\x{2029}]"),
            '[' => {
                class_depth += 1;
                output.push(c);
                if chars.as_str().starts_with('^') {
                    output.extend(chars.next());
                }
                // Here a bracket does not end the class.
                if chars.as_str().starts_with(']') {
                    chars.next();
                    output.push_str(r"\]");
                }
            }
            ']' => {
                class_depth = class_depth.saturating_sub(1);
                output.push(c);
            }
            _ => output.push(c),
        }
    }
    output
}

/// Reads flags such as `?s)` or `?i-s:` after a parenthesis. Returns what they say
/// about `s`, if anything, and whether they are for this group only.
fn flags(rest: &str) -> Option<(Option<bool>, bool)> {
    let rest = rest.strip_prefix('?')?;
    let end = rest.find(|c: char| !c.is_ascii_alphabetic() && c != '-')?;
    let own_group = match rest.as_bytes()[end] {
        b')' => false,
        b':' => true,
        _ => return None,
    };
    let (on, off) = rest[..end].split_once('-').unwrap_or((&rest[..end], ""));
    let dot_all = match (on.contains('s'), off.contains('s')) {
        (_, true) => Some(false),
        (true, _) => Some(true),
        _ => None,
    };
    Some((dot_all, own_group))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dots_match_line_ends_on_request() {
        for (pattern, expected) in [
            ("a.b", false),
            ("(?s)a.b", true),
            ("(?is:a.)b", true),
            ("a[] .]b", false),
            ("a[^] .]b", true),
            ("(?s:a).b", false),
            ("((?s)a).b", false),
            ("(?s)(?-s:a.b)", false),
            ("(?s)(a).b", true),
        ] {
            let pattern = Pattern::whole(pattern).unwrap();
            assert_eq!(pattern.is_match("a\nb"), expected, "{pattern:?}");
        }
    }

    #[test]
    fn quoted_text_is_literal() {
        let pattern = Pattern::whole(r"\Q.*(\E.").unwrap();
        assert!(pattern.is_match(".*(x"));
        assert!(!pattern.is_match("aa(x"));
        assert!(Pattern::whole(r"\Q[").unwrap().is_match("["));
    }

    #[test]
    fn whole_and_find_differ() {
        assert!(Pattern::find("key").unwrap().is_match("a key here"));
        assert!(!Pattern::whole("key").unwrap().is_match("a key here"));
        assert!(Pattern::whole("a|ab").unwrap().is_match("ab"));
    }

    #[test]
    fn perl_classes_are_ascii_as_in_java() {
        assert!(!Pattern::whole(r"\w+").unwrap().is_match("zażółć"));
        assert!(!Pattern::whole(r"\d").unwrap().is_match("٣"));
        assert!(Pattern::whole(r"[\w-]+").unwrap().is_match("a-1"));
    }

    #[test]
    fn lookaround_keeps_ascii_word_boundaries() {
        let pattern = Pattern::find(r"(?!x)\bab\b").unwrap();
        assert_eq!(pattern.find_at("żab ab", 0), Some(2..4));
        assert_eq!(pattern.find_at("cab ab", 0), Some(4..6));
    }

    #[test]
    fn anchors_know_all_line_ends_of_java() {
        let found = |pattern: &str, text: &str| {
            let pattern = Pattern::any_line(pattern).unwrap().unwrap();
            let mut found = Vec::new();
            let mut position = 0;
            while let Some(range) = pattern.find_at(text, position) {
                position = range.end + usize::from(range.is_empty());
                found.push(range.start);
                if position > text.len() {
                    break;
                }
            }
            found
        };
        // The numbers are those of Java.
        assert_eq!(found(r"^\w", "a\rb\nc\r\nd\u{85}e"), [0, 2, 4, 7, 10]);
        assert_eq!(found(r"\w$", "a\rb\nc\r\nd\u{85}e"), [0, 2, 4, 7, 10]);
        assert_eq!(found("^", "a\r\nb\n"), [0, 3]);
        assert_eq!(found("$", "a\r\nb\n"), [1, 4, 5]);
        assert_eq!(found("(?:^|x)b$", "b\u{2028}xb\u{2029}ab"), [0, 4]);
        for pattern in [r"[^a]", r"\^\$", r"\Q^\E", "[$]"] {
            assert!(Pattern::any_line(pattern).unwrap().is_none(), "{pattern}");
        }
    }

    #[test]
    fn an_invalid_pattern_is_reported() {
        assert!(Pattern::find("(").unwrap_err().to_string().contains("'('"));
    }
}
