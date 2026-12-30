//! What Okapi makes of the attributes of an `<alt-trans>`.

use std::borrow::Cow;
use std::cmp::Reverse;

use super::document::Alternative;

/// Okapi's names for the kinds of matches, in order. Up to `EXACT_TEXT_ONLY`, the kind matters
/// more than the score.
const MATCH_TYPES: &[&str] = &[
    "ACCEPTED",
    "HUMAN_RECOMMENDED",
    "EXACT_UNIQUE_ID",
    "EXACT_PREVIOUS_VERSION",
    "EXACT_LOCAL_CONTEXT",
    "EXACT_DOCUMENT_CONTEXT",
    "EXACT_STRUCTURAL",
    "EXACT",
    "EXACT_TEXT_ONLY_UNIQUE_ID",
    "EXACT_TEXT_ONLY_PREVIOUS_VERSION",
    "EXACT_TEXT_ONLY",
];

/// The value of a `match-quality` such as `85`, `85%` or `85.00`. It is 0 if it says nothing.
pub(super) fn score(value: &str) -> i32 {
    let value = value.trim_ascii();
    let value = value.strip_suffix('%').unwrap_or(value);
    let (whole, fraction) = value.split_once('.').unwrap_or((value, "00"));
    let is_number = |digits: &str| digits.bytes().all(|byte| byte.is_ascii_digit());
    if fraction.len() != 2 || !is_number(fraction) || !is_number(whole) {
        return 0;
    }
    whole.parse().unwrap_or(0)
}

/// The kind of a match that only its target says something about.
pub(super) fn match_type(
    state: Option<&str>,
    qualifier: Option<&str>,
) -> Option<Cow<'static, str>> {
    let name = match (state, qualifier) {
        (Some("final" | "signed-off"), _) => "ACCEPTED",
        (_, Some("exact-match")) => "EXACT",
        (_, Some("fuzzy-match")) => "FUZZY",
        (_, Some("mt-suggestion")) => "MT",
        (_, Some("id-match")) => "EXACT_UNIQUE_ID",
        _ => return None,
    };
    Some(name.into())
}

/// Puts the best alternatives for the same text first.
pub(super) fn sort(alternatives: &mut [Alternative<'_>]) {
    let place = |alternative: &Alternative<'_>| {
        let own = alternative.match_type.as_deref();
        let mut types = MATCH_TYPES.iter();
        types
            .position(|known| Some(*known) == own)
            .unwrap_or(MATCH_TYPES.len())
    };
    let text = |alternative: &Alternative<'_>| {
        let mut text = String::new();
        let parts = alternative
            .source
            .iter()
            .flat_map(|(_, source)| &source.parts);
        for part in parts {
            part.fragment.write_with_data(&mut text);
        }
        text.encode_utf16().collect::<Vec<_>>()
    };
    for same in alternatives.chunk_by_mut(|a, b| a.segment == b.segment) {
        if same.len() > 1 {
            same.sort_by_cached_key(|a| (place(a), Reverse(a.score), text(a)));
        }
    }
}
