//! Conversion between JSON string content and text.

use std::borrow::Cow;
use std::ops::Range;

use okapi_core::{Code, TextFragment};

use crate::parser::{Scalar, ScalarKind};

/// Decodes the content of a string.
///
/// Control characters XML cannot carry and unpaired surrogates, which are not
/// text at all, become inline codes so that they survive translation.
pub fn decode(scalar: Scalar<'_>) -> TextFragment<'_> {
    if scalar.kind
        == (ScalarKind::String {
            escaped: false,
            control: false,
        })
        && !scalar.raw.contains(is_noncharacter)
    {
        return TextFragment::plain(scalar.raw);
    }
    let mut text = String::with_capacity(scalar.raw.len());
    let mut codes = Vec::new();
    let mut protect = |text: &String, data: Cow<'static, str>| {
        codes.push(Code {
            id: codes.len() as u32 + 1,
            ..Code::placeholder(text.len(), "x-control", data)
        });
    };
    let mut rest = scalar.raw;
    while let Some(special) = rest.find(|c: char| c == '\\' || c < ' ' || is_noncharacter(c)) {
        text.push_str(&rest[..special]);
        rest = &rest[special..];
        let (length, decoded) = match rest.as_bytes()[0] {
            b'\\' => decode_escape(rest),
            0xEF => (
                '\u{fffe}'.len_utf8(),
                Ok(rest.chars().next().unwrap_or_default()),
            ),
            control => (1, Ok(control as char)),
        };
        match decoded {
            Ok(c) if (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || is_noncharacter(c) => {
                protect(&text, escape_control(c).into())
            }
            Ok(c) => text.push(c),
            Err(Surrogate) => protect(&text, rest[..length].to_owned().into()),
        }
        rest = &rest[length..];
    }
    text.push_str(rest);
    TextFragment {
        text: Cow::Owned(text),
        codes,
    }
}

/// A part of a string as it is written, with what it means.
enum Piece<'a> {
    Text(&'a str),
    Escape(&'a str, char),
}

/// Splits the content of a string at its escapes. An unpaired surrogate, which is not
/// text, means U+FFFD.
fn pieces(mut raw: &str) -> impl Iterator<Item = Piece<'_>> {
    std::iter::from_fn(move || {
        let (length, character) = match raw.find('\\') {
            Some(0) => {
                let (length, decoded) = decode_escape(raw);
                (length, Some(decoded.unwrap_or(char::REPLACEMENT_CHARACTER)))
            }
            Some(backslash) => (backslash, None),
            None if raw.is_empty() => return None,
            None => (raw.len(), None),
        };
        let (piece, rest) = raw.split_at(length);
        raw = rest;
        Some(match character {
            Some(character) => Piece::Escape(piece, character),
            None => Piece::Text(piece),
        })
    })
}

/// Decodes the content of a string that holds a document of its own.
pub fn decode_all(raw: &str) -> Cow<'_, str> {
    if !raw.contains('\\') {
        return Cow::Borrowed(raw);
    }
    let mut output = String::with_capacity(raw.len());
    for piece in pieces(raw) {
        match piece {
            Piece::Text(text) => output.push_str(text),
            Piece::Escape(_, character) => output.push(character),
        }
    }
    Cow::Owned(output)
}

/// Makes `edits`, ordered places in the decoded content with their new text, and leaves
/// everything else as it is written in `raw`.
pub fn replace(
    raw: &str,
    quote: u8,
    escape_slashes: bool,
    edits: &[(Range<usize>, String)],
) -> String {
    let mut output = String::with_capacity(raw.len());
    let mut edits = edits.iter().peekable();
    // The place in the decoded content, and the end of what the last edit replaced.
    let (mut position, mut replaced) = (0, 0);
    let mut insert = |position: usize, output: &mut String| {
        let (span, text) = edits.next_if(|(span, _)| span.start == position)?;
        encode(text, quote, escape_slashes, output);
        Some(span.end)
    };
    let mut before = |position, output: &mut String| {
        while let Some(end) = insert(position, output) {
            replaced = end;
        }
        position < replaced
    };
    for piece in pieces(raw) {
        match piece {
            Piece::Text(text) => {
                for c in text.chars() {
                    if !before(position, &mut output) {
                        output.push(c);
                    }
                    position += c.len_utf8();
                }
            }
            Piece::Escape(escape, c) => {
                if !before(position, &mut output) {
                    output.push_str(escape);
                }
                position += c.len_utf8();
            }
        }
    }
    before(position, &mut output);
    debug_assert!(edits.next().is_none(), "an edit is not at a character");
    output
}

/// The two characters above the control characters that XML forbids.
fn is_noncharacter(c: char) -> bool {
    matches!(c, '\u{fffe}' | '\u{ffff}')
}

struct Surrogate;

/// Decodes the escape at the start of `text`, which the lexer has validated.
fn decode_escape(text: &str) -> (usize, Result<char, Surrogate>) {
    let simple = match text.as_bytes()[1] {
        b'b' => '\u{8}',
        b'f' => '\u{c}',
        b'n' => '\n',
        b'r' => '\r',
        b't' => '\t',
        b'u' => return decode_unicode(text),
        other => other as char,
    };
    (2, Ok(simple))
}

fn decode_unicode(text: &str) -> (usize, Result<char, Surrogate>) {
    let unit = |at: usize| {
        let digits = text.get(at..at + 6)?.strip_prefix("\\u")?;
        u16::from_str_radix(digits, 16).ok()
    };
    let first = unit(0).unwrap_or_default();
    if let Some(c) = char::from_u32(first.into()) {
        return (6, Ok(c));
    }
    match unit(6).map(|second| char::decode_utf16([first, second]).next()) {
        Some(Some(Ok(c))) => (12, Ok(c)),
        _ => (6, Err(Surrogate)),
    }
}

/// Decodes `\uXXXX` and leaves other escapes alone, as Okapi does for keys and
/// for the values it uses as identifiers, notes and metadata.
pub fn decode_unicode_only(raw: &str) -> Cow<'_, str> {
    if !raw.contains("\\u") {
        return Cow::Borrowed(raw);
    }
    let mut output = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(backslash) = rest.find('\\') {
        output.push_str(&rest[..backslash]);
        rest = &rest[backslash..];
        let length = match rest.as_bytes().get(1) {
            Some(b'u') => {
                let (length, decoded) = decode_unicode(rest);
                output.push(decoded.unwrap_or(char::REPLACEMENT_CHARACTER));
                length
            }
            _ => {
                output.push_str(&rest[..2]);
                2
            }
        };
        rest = &rest[length..];
    }
    output.push_str(rest);
    Cow::Owned(output)
}

fn escape_control(c: char) -> String {
    match c {
        '\u{8}' => "\\b".to_owned(),
        '\u{c}' => "\\f".to_owned(),
        _ => format!("\\u{:04x}", c as u32),
    }
}

/// Rewrites the content of a code for a string delimited by apostrophes. Okapi escapes
/// the content of codes that rules find as if every string had quotation marks.
pub fn requote(data: &str) -> String {
    let mut output = String::with_capacity(data.len());
    let mut chars = data.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => output.push_str("\\'"),
            '\\' => match chars.next() {
                Some('"') => output.push('"'),
                escaped => output.extend(std::iter::once('\\').chain(escaped)),
            },
            _ => output.push(c),
        }
    }
    output
}

/// Whether `data` can stand in a string delimited by `quote` as it is.
pub fn is_encoded(data: &str, quote: u8) -> bool {
    let mut bytes = data.bytes();
    while let Some(byte) = bytes.next() {
        let valid = match byte {
            b'\\' => match bytes.next() {
                Some(b'u') => (0..4).all(|_| bytes.next().is_some_and(|b| b.is_ascii_hexdigit())),
                Some(escaped) => b"\\/bfnrt".contains(&escaped) || escaped == quote,
                None => false,
            },
            _ => byte >= b' ' && byte != quote,
        };
        if !valid {
            return false;
        }
    }
    true
}

/// Appends `text` encoded for a string delimited by `quote`.
pub fn encode(text: &str, quote: u8, escape_slashes: bool, output: &mut String) {
    let special = |byte: u8| {
        byte < b' ' || byte == b'\\' || byte == quote || (byte == b'/' && escape_slashes)
    };
    let mut copied = 0;
    for (i, byte) in text.bytes().enumerate().filter(|&(_, byte)| special(byte)) {
        output.push_str(&text[copied..i]);
        copied = i + 1;
        match byte {
            b'\n' => output.push_str("\\n"),
            b'\r' => output.push_str("\\r"),
            b'\t' => output.push_str("\\t"),
            0..b' ' => output.push_str(&escape_control(byte as char)),
            _ => output.extend(['\\', byte as char]),
        }
    }
    output.push_str(&text[copied..]);
}

#[cfg(test)]
mod tests {
    use super::is_encoded;

    #[test]
    fn a_string_may_escape_only_its_own_quote() {
        for (data, quote, expected) in [
            (r#"\""#, b'"', true),
            (r#"\""#, b'\'', false),
            (r"\'", b'\'', true),
            (r"\'", b'"', false),
            (r"\n\u00e9\/", b'\'', true),
            (r"\u00", b'"', false),
            ("\\", b'"', false),
        ] {
            assert_eq!(
                is_encoded(data, quote),
                expected,
                "{data} in {}",
                quote as char
            );
        }
    }
}
