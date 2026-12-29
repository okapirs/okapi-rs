//! Character references, recognised as Internet Explorer did: some may lack the
//! semicolon. Okapi inherits this from its HTML parser.

use crate::entities;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reference {
    pub end: usize,
    /// The character, unless the number is not that of one.
    pub character: Option<char>,
}

/// Reads the reference at `start`, where `text` has an ampersand.
pub fn read(text: &str, start: usize, in_attribute: bool) -> Option<Reference> {
    if text.as_bytes().get(start + 1) != Some(&b'#') {
        return read_entity(text, start);
    }
    let (end, code_point) = read_number(text, start, in_attribute)?;
    let reference = |end, code_point: Option<u32>| Reference {
        end,
        character: code_point.and_then(char::from_u32),
    };
    // Tools that work with UTF-16 write one reference per surrogate.
    if let Some(high @ 0xD800..=0xDBFF) = code_point
        && text[end..].starts_with("&#")
        && let Some((end, Some(low @ 0xDC00..=0xDFFF))) = read_number(text, end, in_attribute)
    {
        let combined = 0x10000 + ((high - 0xD800) << 10) + (low - 0xDC00);
        return Some(reference(end, Some(combined)));
    }
    Some(reference(end, code_point))
}

fn read_number(text: &str, start: usize, in_attribute: bool) -> Option<(usize, Option<u32>)> {
    let bytes = text.as_bytes();
    let hexadecimal = matches!(bytes.get(start + 2), Some(b'x' | b'X'));
    let first = start + 2 + usize::from(hexadecimal);
    let radix = if hexadecimal { 16 } else { 10 };
    let digits = bytes[first.min(bytes.len())..]
        .iter()
        .take_while(|&&b| (b as char).is_digit(radix))
        .count();
    if digits == 0 {
        return None;
    }
    let end = first + digits;
    let code_point = u32::from_str_radix(&text[first..end], radix)
        .ok()
        .filter(|&code_point| code_point <= char::MAX as u32);
    if bytes.get(end) == Some(&b';') {
        return Some((end + 1, code_point));
    }
    let accepted = !hexadecimal || in_attribute;
    (accepted && code_point.is_some()).then_some((end, code_point))
}

fn read_entity(text: &str, start: usize) -> Option<Reference> {
    let bytes = &text.as_bytes()[start + 1..];
    let length = bytes
        .iter()
        .take(entities::LONGEST_NAME + 1)
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    if length > entities::LONGEST_NAME {
        return None;
    }
    let end = start + 1 + length;
    let character = entities::character(&text[start + 1..end])?;
    let terminated = bytes.get(length) == Some(&b';');
    // Without the semicolon only the oldest entities count.
    (terminated || character <= '\u{ff}').then_some(Reference {
        end: end + usize::from(terminated),
        character: Some(character),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Option<(usize, Option<char>)> {
        read(text, 0, false).map(|r| (r.end, r.character))
    }

    #[test]
    fn terminated_references() {
        assert_eq!(text("&amp;x"), Some((5, Some('&'))));
        assert_eq!(text("&Alpha;"), Some((7, Some('Α'))));
        assert_eq!(text("&#65;"), Some((5, Some('A'))));
        assert_eq!(text("&#x1F600;"), Some((9, Some('😀'))));
        assert_eq!(text("&#55357;&#56832;"), Some((16, Some('😀'))));
    }

    #[test]
    fn missing_semicolons() {
        assert_eq!(text("&copy 2020"), Some((5, Some('©'))));
        assert_eq!(text("&#65"), Some((4, Some('A'))));
        assert_eq!(text("&alpha x"), None);
        assert_eq!(text("&#x41 "), None);
        let in_attribute = read("&#x41 ", 0, true).unwrap();
        assert_eq!(in_attribute.character, Some('A'));
    }

    #[test]
    fn not_references() {
        for other in [
            "&",
            "& ",
            "&;",
            "&#",
            "&#;",
            "&#x;",
            "&unknown;",
            "&ampx;",
            "&żó;",
        ] {
            assert_eq!(text(other), None, "{other}");
        }
    }

    #[test]
    fn numbers_that_are_not_characters() {
        for bad in ["&#xD800;", "&#1114112;", "&#99999999999;"] {
            assert_eq!(text(bad), Some((bad.len(), None)), "{bad}");
        }
    }
}
