//! Checks XML documents and parts of them, as a merge must not break any.

use std::cell::OnceCell;
use std::collections::HashSet;

use memchr::{memchr, memchr_iter, memmem};

use crate::encode::reference;
use crate::parser::{is_xml_name, is_xml_name_start};

/// The names of tags in a part of a document whose partners are not in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Unmatched<'a> {
    ends: Vec<&'a str>,
    starts: Vec<&'a str>,
}

/// Reads a part of a document that is between tags and does not begin in a CDATA section.
/// Returns nothing if no well-formed document can have it there.
pub fn unmatched(xml: &str) -> Option<Unmatched<'_>> {
    has_xml_characters(xml)
        .then(|| read(xml))?
        .map(|(unmatched, _)| unmatched)
}

/// Whether a merge can make `merged` of a document. It has to be well-formed if the document is,
/// with the same document type. That is only read as far as needed to find its end.
pub fn checker<'d>(original: &'d str) -> impl Fn(&str) -> bool + 'd {
    let is_well_formed = OnceCell::new();
    let own_start = OnceCell::new();
    move |merged| {
        let is_fine = start(merged).is_some_and(|start| {
            start == *own_start.get_or_init(|| self::start(original).unwrap_or_default())
                && is_whole(merged, start)
        });
        let is_original_fine = || start(original).is_some_and(|start| is_whole(original, start));
        is_fine || !*is_well_formed.get_or_init(is_original_fine)
    }
}

/// The start of a document up to the end of its document type, or of its declaration if it has
/// none.
fn start(xml: &str) -> Option<&str> {
    let text = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let mut rest = match text.strip_prefix("<?xml") {
        Some(declaration) if declaration.starts_with([' ', '\t', '\r', '\n']) => {
            after(declaration, "?>")?
        }
        _ => text,
    };
    let mut end = xml.len() - rest.len();
    // Whatever is before the document type can also be before the root element.
    loop {
        rest = trim_start(rest);
        rest = match after_miscellaneous(rest) {
            Some(rest) => rest?,
            None => break,
        };
    }
    if let Some(document_type) = rest.strip_prefix("<!DOCTYPE") {
        end = xml.len() - after_document_type(document_type)?.len();
    }
    Some(&xml[..end])
}

/// Whether a document is well-formed after its start.
fn is_whole(xml: &str, start: &str) -> bool {
    let content = &xml[start.len()..];
    has_xml_characters(content)
        && read(content).is_some_and(|(unmatched, outside)| {
            let is_one = outside.elements == 1 && !outside.has_text;
            is_one && unmatched == Unmatched::default()
        })
}

/// What a part of a document has outside of all elements that begin in it.
#[derive(Default)]
struct Outside {
    elements: usize,
    has_text: bool,
}

fn read(xml: &str) -> Option<(Unmatched<'_>, Outside)> {
    let mut unmatched = Unmatched::default();
    let mut outside = Outside::default();
    let mut rest = xml;
    loop {
        let start = memchr(b'<', rest.as_bytes()).unwrap_or(rest.len());
        let (text, tag) = rest.split_at(start);
        if !is_text(text) {
            return None;
        }
        let is_outside = unmatched.starts.is_empty();
        outside.has_text |= is_outside && !trim_start(text).is_empty();
        if tag.is_empty() {
            return Some((unmatched, outside));
        }
        rest = if let Some(rest) = after_miscellaneous(tag) {
            rest?
        } else if let Some(section) = tag.strip_prefix("<![CDATA[") {
            outside.has_text |= is_outside;
            after(section, "]]>")?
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
            outside.elements += usize::from(is_outside);
            if !is_empty {
                unmatched.starts.push(name);
            }
            rest
        };
    }
}

/// What follows the comment or processing instruction that `text` begins with. Nothing if it
/// does not begin with one, and nothing inside if that is not well-formed.
fn after_miscellaneous(text: &str) -> Option<Option<&str>> {
    if let Some(comment) = text.strip_prefix("<!--") {
        return Some(after(comment, "--").and_then(|rest| rest.strip_prefix('>')));
    }
    let (name, rest) = split_name(text.strip_prefix("<?")?)?;
    let is_allowed = !name.eq_ignore_ascii_case("xml")
        && (rest.starts_with("?>") || trim_start(rest).len() < rest.len());
    Some(after(rest, "?>").filter(|_| is_allowed))
}

/// What follows a document type, whose name `text` begins with.
fn after_document_type(text: &str) -> Option<&str> {
    let mut rest = text;
    let mut is_inside = false;
    loop {
        rest = &rest[rest.find(['"', '\'', '[', ']', '<', '>'])?..];
        if is_inside && let Some(after) = after_miscellaneous(rest) {
            rest = after?;
            continue;
        }
        let (first, after) = rest.split_at(1);
        rest = match first {
            "[" if !is_inside => {
                is_inside = true;
                after
            }
            "]" if is_inside => return trim_start(after).strip_prefix('>'),
            ">" if !is_inside => return Some(after),
            "<" if is_inside => after_declaration(after.strip_prefix('!')?)?,
            "\"" | "'" if !is_inside => after.split_once(first)?.1,
            _ => return None,
        };
    }
}

/// What follows a declaration inside a document type.
fn after_declaration(mut text: &str) -> Option<&str> {
    loop {
        text = &text[text.find(['"', '\'', '<', '>'])?..];
        let (first, after) = text.split_at(1);
        text = match first {
            ">" => return Some(after),
            "<" => return None,
            quote => after.split_once(quote)?.1,
        };
    }
}

fn has_xml_characters(text: &str) -> bool {
    let is_control = |b: u8| b < b' ' && !matches!(b, b'\t' | b'\n' | b'\r');
    let has_control = text
        .as_bytes()
        .chunks(1024)
        .any(|bytes| bytes.iter().fold(false, |found, &b| found | is_control(b)));
    let has = |c: &str| memmem::find(text.as_bytes(), c.as_bytes()).is_some();
    !has_control && !has("\u{fffe}") && !has("\u{ffff}")
}

fn after<'a>(text: &'a str, end: &str) -> Option<&'a str> {
    memmem::find(text.as_bytes(), end.as_bytes()).map(|at| &text[at + end.len()..])
}

fn trim_start(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\r', '\n'])
}

fn split_name(text: &str) -> Option<(&str, &str)> {
    let length = text.find(|c| !is_xml_name(c)).unwrap_or(text.len());
    text.starts_with(is_xml_name_start)
        .then(|| text.split_at(length))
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

    fn is_well_formed(xml: &str) -> bool {
        start(xml).is_some_and(|start| is_whole(xml, start))
    }

    #[test]
    fn reads_whole_documents() {
        for good in [
            "<a/>",
            "\u{feff}<?xml version=\"1.0\"?>\n<!-- c --><?p?><a>b</a> <!-- c -->\n",
            "<!DOCTYPE a SYSTEM \"]>\" [<!-- [\" ]> --><?p ]> ?>%e;<!ENTITY e ']>'>] ><a>&e;</a>",
            "<!DOCTYPE a><a><![CDATA[]]></a>",
        ] {
            assert!(is_well_formed(good), "{good}");
        }
        for bad in [
            "",
            "a",
            "<a/><b/>",
            "<a/>b",
            "a<b/>",
            "<a>",
            "</a><a>",
            "<a/><![CDATA[]]>",
            " <?xml version=\"1.0\"?><a/>",
            "<a>\u{1}</a>",
            "<a b='\u{ffff}'/>",
            "<!DOCTYPE a [<!-- [b] -->\n]&gt; <a/>",
            "<!DOCTYPE a [<a/>",
            "<a/><!DOCTYPE a>",
        ] {
            assert!(!is_well_formed(bad), "{bad}");
        }
        // Text can be anywhere in a document type for this parser, but a merge writes none.
        let checker = checker("<!DOCTYPE a [<!-- [b] -->\n]><a/>");
        assert!(checker("<!DOCTYPE a [<!-- [b] -->\n]><a>b</a>"));
        assert!(!checker("<!DOCTYPE a [<!-- [b] -->\n] ><a/>"));
        assert!(!checker("<!DOCTYPE a [<!-- [b] -->\nb ]><a/>"));
        assert!(super::checker("<a>")("<b"));
    }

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
            "&#;",
            "&#xg;",
            "\u{1}",
            "<? a?>",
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
