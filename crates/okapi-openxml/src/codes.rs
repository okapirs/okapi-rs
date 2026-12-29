//! Codes for text that the rules in the options protect.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use okapi_core::{Code, CodeFinder, CodeKind, FOUND_CODE_TYPE, TextFragment};

/// A text before some of it became codes.
#[derive(Debug)]
pub(crate) struct Unprotected {
    pub text: String,
    /// The places of its codes in the text.
    offsets: Vec<usize>,
    /// What each code of the new text stands for.
    pieces: Vec<Piece>,
}

/// A piece of the text, and the numbers of the codes in it.
#[derive(Debug, Clone, Default)]
struct Piece {
    text: Range<usize>,
    codes: Range<usize>,
}

/// A part of what a code stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodePart<'u> {
    Text(&'u str),
    /// A code of the text before, by its number.
    Code(usize),
}

impl Unprotected {
    /// What the code with this number stands for.
    pub fn parts(&self, number: usize) -> impl Iterator<Item = CodePart<'_>> {
        let Piece { text, mut codes } = self.pieces.get(number).cloned().unwrap_or_default();
        let mut copied = text.start;
        std::iter::from_fn(move || {
            let next = codes.start;
            let end = match codes.is_empty() {
                true => text.end,
                false => self.offsets[next],
            };
            if copied < end {
                let start = std::mem::replace(&mut copied, end);
                return Some(CodePart::Text(&self.text[start..end]));
            }
            codes.next().map(CodePart::Code)
        })
    }
}

/// The text as Okapi's rules see it, where two characters stand for each code, and the places
/// of these.
fn with_marks(fragment: &TextFragment<'_>) -> (String, Vec<Range<usize>>) {
    let TextFragment { text, codes } = fragment;
    let mut marked = String::with_capacity(text.len() + codes.len() * 6);
    let mut marks = Vec::with_capacity(codes.len());
    let mut copied = 0;
    for (number, code) in codes.iter().enumerate() {
        marked.push_str(&text[copied..code.offset]);
        copied = code.offset;
        let start = marked.len();
        marked.push(match code.kind {
            CodeKind::Open if code.paired => '\u{e101}',
            CodeKind::Close if code.paired => '\u{e102}',
            _ => '\u{e103}',
        });
        let number = u32::try_from(number).ok();
        let number = number.and_then(|number| char::from_u32(0xE110 + number));
        marked.push(number.unwrap_or('\u{fffd}'));
        marks.push(start..marked.len());
    }
    marked.push_str(&text[copied..]);
    (marked, marks)
}

/// Makes codes of what `finder` finds in `fragment`, as Okapi does. The codes in between
/// become part of the new ones, but never one end of a pair alone. Returns nothing if there is
/// nothing to protect.
pub(crate) fn protect<'t>(
    finder: &CodeFinder,
    fragment: &TextFragment<'t>,
) -> Option<(TextFragment<'t>, Unprotected)> {
    let TextFragment { text, codes } = fragment;
    let (marked, marks) = match codes.is_empty() {
        true => (Cow::Borrowed(&**text), Vec::new()),
        false => {
            let (marked, marks) = with_marks(fragment);
            (Cow::Owned(marked), marks)
        }
    };
    // The place in the text without marks, and how many codes come before it.
    let place_of = |place: usize| {
        let before = marks.partition_point(|mark| mark.start < place);
        let Some(last) = before.checked_sub(1) else {
            return Some((place, 0));
        };
        // Nothing if it is inside of the mark.
        let after_mark = place.checked_sub(marks[last].end)?;
        Some((codes[last].offset + after_mark, before))
    };

    let mut protector = Protector {
        fragment,
        copied: 0,
        passed: 0,
        text: String::new(),
        codes: Vec::new(),
        pieces: Vec::new(),
    };
    let mut last_id = codes.iter().map(|code| code.id).max().unwrap_or(0);
    let mut has_found = false;
    for found in finder.matches(&marked) {
        let places = place_of(found.start).zip(place_of(found.end));
        let Some(((start, first), (end, after))) = places else {
            continue;
        };
        let inner = &codes[first..after];
        if splits_pair(inner) {
            continue;
        }
        has_found = true;
        protector.copy_to(start, first);
        let piece = Piece {
            text: start..end,
            codes: first..after,
        };
        let mut data = String::new();
        let mut copied = start;
        for code in inner {
            data.push_str(&text[copied..code.offset]);
            data.push_str(&code.data);
            copied = code.offset;
        }
        data.push_str(&text[copied..end]);
        last_id += 1;
        protector.codes.push(Code {
            id: last_id,
            ..Code::placeholder(protector.text.len(), FOUND_CODE_TYPE, data)
        });
        protector.pieces.push(piece);
        (protector.copied, protector.passed) = (end, after);
    }
    if !has_found {
        return None;
    }
    protector.copy_to(text.len(), codes.len());
    let before = Unprotected {
        text: text.to_string(),
        offsets: codes.iter().map(|code| code.offset).collect(),
        pieces: protector.pieces,
    };
    let after = TextFragment {
        text: protector.text.into(),
        codes: protector.codes,
    };
    Some((after, before))
}

/// The new text as far as it is known.
struct Protector<'f, 't> {
    fragment: &'f TextFragment<'t>,
    /// How much of the old text is in the new one, and how many of its codes.
    copied: usize,
    passed: usize,
    text: String,
    codes: Vec<Code<'t>>,
    pieces: Vec<Piece>,
}

impl Protector<'_, '_> {
    /// Copies the text up to `end`, with all codes before the one with the number `code`.
    fn copy_to(&mut self, end: usize, code: usize) {
        let TextFragment { text, codes } = self.fragment;
        for (number, code) in codes.iter().enumerate().take(code).skip(self.passed) {
            self.text.push_str(&text[self.copied..code.offset]);
            self.copied = code.offset;
            self.codes.push(Code {
                offset: self.text.len(),
                ..code.clone()
            });
            self.pieces.push(Piece {
                text: code.offset..code.offset,
                codes: number..number + 1,
            });
        }
        self.text.push_str(&text[self.copied..end]);
        (self.copied, self.passed) = (end, code);
    }
}

/// Whether only one end of a pair is among these.
fn splits_pair(codes: &[Code<'_>]) -> bool {
    let mut ends: HashMap<u32, (bool, bool)> = HashMap::new();
    for code in codes.iter().filter(|code| code.paired) {
        let (starts, closes) = ends.entry(code.id).or_default();
        *starts |= code.kind == CodeKind::Open;
        *closes |= code.kind == CodeKind::Close;
    }
    ends.values().any(|(starts, closes)| starts != closes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(offset: usize, id: u32, kind: CodeKind) -> Code<'static> {
        let data = match kind {
            CodeKind::Open => format!("<run{id}>"),
            CodeKind::Close => format!("</run{id}>"),
            CodeKind::Placeholder => format!("<tags{id}/>"),
        };
        Code {
            id,
            kind,
            paired: kind != CodeKind::Placeholder,
            ..Code::placeholder(offset, "", data)
        }
    }

    fn show(fragment: &TextFragment<'_>) -> Vec<(usize, u32, String)> {
        let codes = fragment.codes.iter();
        codes
            .map(|code| (code.offset, code.id, code.data.to_string()))
            .collect()
    }

    #[test]
    fn codes_in_a_match_join_it_and_others_keep_their_numbers() {
        use CodeKind::{Close, Open, Placeholder};
        let fragment = TextFragment {
            text: "a {x} b {y} c".into(),
            codes: vec![
                code(1, 1, Placeholder),
                code(3, 2, Open),
                code(4, 2, Close),
                code(9, 3, Open),
                code(12, 3, Close),
            ],
        };
        let finder = CodeFinder::new(&[r"\{[^}]*\}"]).unwrap();
        let (found, before) = protect(&finder, &fragment).unwrap();
        // The second one would take one end of a pair.
        assert_eq!(found.text, "a  b {y} c");
        let expected = [
            (1, 1, "<tags1/>".to_owned()),
            (2, 4, "{<run2>x</run2>}".to_owned()),
            (6, 3, "<run3>".to_owned()),
            (9, 3, "</run3>".to_owned()),
        ];
        assert_eq!(show(&found), expected);
        use CodePart::{Code, Text};
        let parts_of = |number| before.parts(number).collect::<Vec<_>>();
        assert_eq!(parts_of(0), [Code(0)]);
        let parts = [Text("{"), Code(1), Text("x"), Code(2), Text("}")];
        assert_eq!(parts_of(1), parts);
        assert_eq!(parts_of(3), [Code(4)]);
        assert_eq!(parts_of(4), []);
    }

    #[test]
    fn a_text_can_have_thousands_of_codes() {
        // From 7,920 on, the characters for their numbers take more bytes.
        let count = 8000;
        let tabs = (0..count).map(|n| code(n as usize * 2, n + 1, CodeKind::Placeholder));
        let fragment = TextFragment {
            text: format!("{}see {{1}} and żółw {{2}}", "ż".repeat(count as usize)).into(),
            codes: tabs.collect(),
        };
        let finder = CodeFinder::new(&[r"\{\d\}"]).unwrap();
        let (found, _) = protect(&finder, &fragment).unwrap();
        assert!(found.text.ends_with("żsee  and żółw "));
        let found = show(&found);
        let last = [
            (16_004, 8001, "{1}".to_owned()),
            (16_017, 8002, "{2}".to_owned()),
        ];
        assert_eq!(found[8000..], last);
    }

    #[test]
    fn a_rule_sees_the_codes_in_the_text() {
        let fragment = TextFragment {
            text: "{1} {2}".into(),
            codes: vec![code(1, 1, CodeKind::Placeholder)],
        };
        let finder = CodeFinder::new(&[r"\{\d\}"]).unwrap();
        let (found, _) = protect(&finder, &fragment).unwrap();
        assert_eq!(found.text, "{1} ");
        // This one matches one half of what stands for a code as well.
        let finder = CodeFinder::new(&["[^ {]"]).unwrap();
        let (found, _) = protect(&finder, &fragment).unwrap();
        assert_eq!(found.text, "{ {");
        assert!(protect(&CodeFinder::new(&["x"]).unwrap(), &fragment).is_none());
    }
}
