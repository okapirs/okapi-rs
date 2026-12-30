//! Checks parts of an XML document, as a merge must not break it.

use std::collections::HashSet;

use memchr::{memchr, memchr_iter, memmem};

use crate::encode::reference;

/// The names of tags in a part of a document whose partners are not in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Unmatched<'a> {
    ends: Vec<&'a str>,
    starts: Vec<&'a str>,
}

/// Reads a part of a document that is between tags and does not begin in a CDATA section.
/// Returns nothing if no well-formed document can have it there.
pub fn unmatched(xml: &str) -> Option<Unmatched<'_>> {
    let mut unmatched = Unmatched::default();
    let mut rest = xml;
    loop {
        let Some(start) = memchr(b'<', rest.as_bytes()) else {
            return is_text(rest).then_some(unmatched);
        };
        let (text, tag) = rest.split_at(start);
        if !is_text(text) {
            return None;
        }
        rest = if let Some(comment) = tag.strip_prefix("<!--") {
            after(comment, "--")?.strip_prefix('>')?
        } else if let Some(section) = tag.strip_prefix("<![CDATA[") {
            after(section, "]]>")?
        } else if let Some(instruction) = tag.strip_prefix("<?") {
            after(instruction, "?>")?
        } else if let Some(end) = tag.strip_prefix("</") {
            let (name, end) = split_name(end)?;
            match unmatched.starts.pop() {
                Some(start) if start != name => return None,
                Some(_) => {}
                None => unmatched.ends.push(name),
            }
            trim_start(end).strip_prefix('>')?
        } else {
            let (name, attributes) = split_name(&tag[1..])?;
            let (is_empty, rest) = after_attributes(attributes)?;
            if !is_empty {
                unmatched.starts.push(name);
            }
            rest
        };
    }
}

fn after<'a>(text: &'a str, end: &str) -> Option<&'a str> {
    memmem::find(text.as_bytes(), end.as_bytes()).map(|at| &text[at + end.len()..])
}

fn trim_start(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\r', '\n'])
}

fn split_name(text: &str) -> Option<(&str, &str)> {
    let is_start = |c: char| c.is_ascii_alphabetic() || c == '_' || c == ':' || !c.is_ascii();
    let is_part = |c| is_start(c) || c.is_ascii_digit() || c == '-' || c == '.';
    let length = text.find(|c| !is_part(c)).unwrap_or(text.len());
    text.starts_with(is_start).then(|| text.split_at(length))
}

/// Reads up to the end of a start tag. Says whether that is the whole element, and what
/// follows it.
fn after_attributes(mut rest: &str) -> Option<(bool, &str)> {
    let mut names = HashSet::new();
    loop {
        let next = trim_start(rest);
        if let Some(rest) = next.strip_prefix('>') {
            return Some((false, rest));
        }
        if let Some(rest) = next.strip_prefix("/>") {
            return Some((true, rest));
        }
        if next.len() == rest.len() {
            return None;
        }
        let (name, value) = split_name(next)?;
        let value = trim_start(trim_start(value).strip_prefix('=')?);
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, after) = value[1..].split_once(quote)?;
        if !names.insert(name) || value.contains('<') || !has_references(value) {
            return None;
        }
        rest = after;
    }
}

fn is_text(text: &str) -> bool {
    has_references(text) && memmem::find(text.as_bytes(), b"]]>").is_none()
}

/// Whether each ampersand begins a reference.
fn has_references(text: &str) -> bool {
    memchr_iter(b'&', text.as_bytes()).all(|at| reference(&text[at..]).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_is_not_well_formed() {
        for good in [
            "",
            "a ]] > b &amp; &#13; &é;",
            "a</b> c <d e='\"' f = \"'>\" >",
            "<a/><b /><c></c ><!-- - > --><?x < & ?><![CDATA[<a & ]] ]>]]>",
        ] {
            assert!(unmatched(good).is_some(), "{good}");
        }
        for bad in [
            "a ]]> b",
            "a & b",
            "&;",
            "a < b",
            "<a",
            "<a b>",
            "<a b=c>",
            "<a b=''c=''>",
            "<a b='' b=''>",
            "<a b='<'>",
            "<a b='&'>",
            "<a></b>",
            "<a></b></a>",
            "<!-- -- -->",
            "<!-- --->",
            "<?a",
            "<!a>",
            "<![CDATA[a",
            "</a b>",
        ] {
            assert_eq!(unmatched(bad), None, "{bad}");
        }
        let half = unmatched("a</b><c></c></d><e><f/><g>").unwrap();
        assert_eq!((half.ends, half.starts), (vec!["b", "d"], vec!["e", "g"]));
    }
}
