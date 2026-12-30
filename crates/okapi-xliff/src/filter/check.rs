//! What the XML reader does not check itself.

use std::ops::Range;

const XML: &str = "http://www.w3.org/XML/1998/namespace";

type Result<T> = std::result::Result<T, &'static str>;

/// Which parts of a document were there already.
#[derive(Default)]
pub(super) struct Prolog {
    has_doctype: bool,
    has_root: bool,
}

impl Prolog {
    /// A start tag outside all others.
    pub fn root(&mut self) -> Result<()> {
        match std::mem::replace(&mut self.has_root, true) {
            true => Err("a second root element"),
            false => Ok(()),
        }
    }

    pub fn doctype(&mut self) -> Result<()> {
        match std::mem::replace(&mut self.has_doctype, true) || self.has_root {
            true => Err("a document type where none can be"),
            false => Ok(()),
        }
    }
}

/// The XML declaration, given all of it and its place.
pub(super) fn declaration(declaration: &str, at: Range<usize>) -> Result<()> {
    const WRONG: &str = "wrong XML declaration";
    if at.start != 0 {
        return Err("an XML declaration that is not at the start");
    }
    let content = declaration
        .strip_prefix("<?xml")
        .and_then(|rest| rest.strip_suffix("?>"));
    let mut expected = ["version", "encoding", "standalone"].iter();
    let mut is_first = true;
    for attribute in Attributes(content.ok_or(WRONG)?) {
        let (name, value) = attribute?;
        // Each can be missing but the first.
        let is_right = match std::mem::take(&mut is_first) {
            true => expected.next() == Some(&name),
            false => expected.any(|expected| *expected == name),
        };
        let is_known = match name {
            "version" => matches!(value, "1.0" | "1.1"),
            "standalone" => matches!(value, "yes" | "no"),
            _ => !value.is_empty(),
        };
        if !is_right || !is_known {
            return Err(WRONG);
        }
    }
    match is_first {
        true => Err(WRONG),
        false => Ok(()),
    }
}

/// A processing instruction, given what is between `<?` and `?>`.
pub(super) fn instruction(content: &str) -> Result<()> {
    let name = content.split(is_space).next().unwrap_or_default();
    match is_name(name) && !name.contains(':') && !name.eq_ignore_ascii_case("xml") {
        true => Ok(()),
        false => Err("wrong name of a processing instruction"),
    }
}

/// A start tag or an empty one, given all of it. `namespace` knows the prefixes, also those that
/// the tag declares.
pub(super) fn start_tag<'n>(tag: &str, namespace: impl Fn(&str) -> Option<&'n str>) -> Result<()> {
    const UNKNOWN: &str = "a prefix that is not declared";
    let content = tag.strip_prefix('<').and_then(|tag| tag.strip_suffix('>'));
    let content = content.ok_or("wrong tag")?;
    let content = content.strip_suffix('/').unwrap_or(content);
    let (name, attributes) = content.split_at(content.find(is_space).unwrap_or(content.len()));
    if let (Some(prefix), _) = split(name)?
        && namespace(prefix).is_none()
    {
        return Err(UNKNOWN);
    }
    // Two prefixes can stand for the same.
    let mut names = Vec::new();
    for attribute in Attributes(attributes) {
        let (name, value) = attribute?;
        names.push(match split(name)? {
            (Some("xmlns"), prefix) => {
                let is_wrong = match prefix {
                    "xmlns" => true,
                    "xml" => value != XML,
                    _ => value.is_empty(),
                };
                if is_wrong {
                    return Err("wrong namespace");
                }
                (Some("xmlns"), prefix)
            }
            (Some("xml"), name) => (Some(XML), name),
            (Some(prefix), name) => (Some(namespace(prefix).ok_or(UNKNOWN)?), name),
            (None, name) => (None, name),
        });
    }
    names.sort_unstable();
    match names.windows(2).any(|names| names[0] == names[1]) {
        true => Err("an attribute that is there twice"),
        false => Ok(()),
    }
}

/// The attributes in a text, or what is wrong with them.
struct Attributes<'t>(&'t str);

impl<'t> Iterator for Attributes<'t> {
    type Item = Result<(&'t str, &'t str)>;

    fn next(&mut self) -> Option<Self::Item> {
        let rest = self.0.trim_start_matches(is_space);
        if rest.is_empty() {
            return None;
        }
        if rest.len() == self.0.len() {
            return Some(Err("no space before an attribute"));
        }
        let attribute = (|| {
            let (name, rest) = rest.split_once('=')?;
            let rest = rest.trim_start_matches(is_space);
            let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let (value, rest) = rest[1..].split_once(quote)?;
            self.0 = rest;
            Some((name.trim_end_matches(is_space), value))
        })();
        Some(match attribute {
            Some((name, value)) if is_name(name) && !value.contains('<') => Ok((name, value)),
            _ => Err("wrong attribute"),
        })
    }
}

/// The prefix of a name and the rest.
fn split(name: &str) -> Result<(Option<&str>, &str)> {
    let (prefix, local) = match name.split_once(':') {
        Some((prefix, local)) => (Some(prefix), local),
        None => (None, name),
    };
    match is_name(local) && !local.contains(':') && prefix.is_none_or(is_name) {
        true => Ok((prefix, local)),
        false => Err("wrong name"),
    }
}

fn is_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(starts_name)
        && chars.all(|c| {
            starts_name(c)
                || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}')
                || matches!(c, '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
        })
}

fn starts_name(c: char) -> bool {
    matches!(c, 'a'..='z' | 'A'..='Z' | '_' | ':')
        || matches!(c, '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}')
        || matches!(c, '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}')
        || matches!(c, '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}')
        || matches!(c, '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

pub(super) fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}
