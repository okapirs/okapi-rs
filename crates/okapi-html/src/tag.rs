//! A start tag with the text that translators see for it.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::ops::Range;

use crate::parser::{Attribute, Tag};
use crate::{entities, reference};

/// A start tag and its attributes.
#[derive(Debug)]
pub struct StartTag<'t, 'a> {
    pub input: &'a str,
    pub tag: Tag<'a>,
    pub attributes: &'t [Attribute],
    /// The last attribute of each name in lower case, if there are many.
    by_name: OnceCell<HashMap<String, usize>>,
}

/// From how many attributes on a map is worth it.
const MANY: usize = 16;

impl<'t, 'a> StartTag<'t, 'a> {
    pub fn new(input: &'a str, tag: Tag<'a>, attributes: &'t [Attribute]) -> Self {
        Self {
            input,
            tag,
            attributes,
            by_name: OnceCell::new(),
        }
    }

    pub fn name(&self, attribute: &Attribute) -> &'a str {
        &self.input[attribute.name.clone()]
    }

    /// The value of an attribute. If it occurs twice, the last one counts.
    pub fn value(&self, name: &str) -> Option<Cow<'a, str>> {
        let attribute = if self.attributes.len() < MANY {
            let mut attributes = self.attributes.iter().rev();
            attributes.find(|a| self.name(a).eq_ignore_ascii_case(name))?
        } else {
            let by_name = self.by_name.get_or_init(|| {
                let names = self.attributes.iter().map(|a| self.name(a));
                let names = names.map(str::to_ascii_lowercase);
                names.enumerate().map(|(i, name)| (name, i)).collect()
            });
            &self.attributes[*by_name.get(&name.to_ascii_lowercase())?]
        };
        attribute
            .value
            .clone()
            .map(|value| decode(&self.input[value]))
    }

    /// What to show for this tag.
    pub fn show(&self, tidy: bool) -> Shown<'t, 'a> {
        if !tidy || self.attributes.iter().all(|attribute| attribute.quoted) {
            return Shown {
                text: Cow::Borrowed(&self.input[self.tag.span()]),
                attributes: ShownAttributes::AsWritten {
                    tag_start: self.tag.start,
                    attributes: self.attributes,
                },
            };
        }
        // Okapi rewrites such a tag, which leaves one attribute of each name. It has
        // the place of the first and the value of the last.
        let mut text = format!("<{}", self.tag.name);
        let mut shown: Vec<(usize, ShownAttribute)> = Vec::new();
        // Taken out when written.
        let names = self.attributes.iter().map(|a| self.name(a));
        let mut last_of: HashMap<&str, usize> = names.zip(0..).collect();
        for attribute in self.attributes {
            let name = self.name(attribute);
            let Some(last) = last_of.remove(name) else {
                continue;
            };
            text.push(' ');
            let start = text.len();
            text.push_str(name);
            let mut value = text.len()..text.len();
            if let Some(range) = &self.attributes[last].value {
                text.push_str("=\"");
                value.start = text.len();
                encode(&decode(&self.input[range.clone()]), &mut text);
                value.end = text.len();
                text.push('"');
            }
            let whole = start..text.len();
            shown.push((last, ShownAttribute { whole, value }));
        }
        text.push_str(match self.tag.is_self_closing(self.input) {
            true => " />",
            false => ">",
        });
        Shown {
            text: Cow::Owned(text),
            attributes: ShownAttributes::Rewritten(shown),
        }
    }
}

#[derive(Debug)]
pub struct Shown<'t, 'a> {
    pub text: Cow<'a, str>,
    attributes: ShownAttributes<'t>,
}

#[derive(Debug)]
enum ShownAttributes<'t> {
    AsWritten {
        tag_start: usize,
        attributes: &'t [Attribute],
    },
    /// With the index of each attribute among those of the tag.
    Rewritten(Vec<(usize, ShownAttribute)>),
}

/// Where an attribute is in the shown text.
#[derive(Debug, Clone)]
pub struct ShownAttribute {
    pub whole: Range<usize>,
    pub value: Range<usize>,
}

impl Shown<'_, '_> {
    /// The attributes, by index among those of the tag.
    pub fn attributes(&self) -> impl Iterator<Item = (usize, ShownAttribute)> {
        let count = match &self.attributes {
            ShownAttributes::AsWritten { attributes, .. } => attributes.len(),
            ShownAttributes::Rewritten(shown) => shown.len(),
        };
        (0..count).map(|i| match &self.attributes {
            ShownAttributes::AsWritten {
                tag_start,
                attributes,
            } => {
                let attribute = &attributes[i];
                let shift = |range: Range<usize>| range.start - tag_start..range.end - tag_start;
                let whole = shift(attribute.name.start..attribute.end());
                let value = attribute.value.clone().map(shift);
                let value = value.unwrap_or(whole.end..whole.end);
                (i, ShownAttribute { whole, value })
            }
            ShownAttributes::Rewritten(shown) => shown[i].clone(),
        })
    }
}

/// The value of an attribute without its character references.
pub fn decode(value: &str) -> Cow<'_, str> {
    if !value.contains('&') {
        return Cow::Borrowed(value);
    }
    let mut output = String::with_capacity(value.len());
    let mut copied = 0;
    let mut position = 0;
    while let Some(found) = value[position..].find('&') {
        let start = position + found;
        position = start + 1;
        if let Some(reference) = reference::read(value, start, true) {
            output.push_str(&value[copied..start]);
            output.push(reference.character.unwrap_or('\u{ffff}'));
            position = reference.end;
            copied = position;
        }
    }
    output.push_str(&value[copied..]);
    Cow::Owned(output)
}

/// The parts of an attribute's value in order, with the character that each reference
/// stands for. [`decode`] joins them.
pub fn references(value: &str) -> Vec<(Range<usize>, Option<char>)> {
    let mut parts = Vec::new();
    let mut copied = 0;
    let mut position = 0;
    while let Some(found) = value[position..].find('&') {
        let start = position + found;
        position = start + 1;
        if let Some(reference) = reference::read(value, start, true) {
            parts.push((copied..start, None));
            let character = reference.character.unwrap_or('\u{ffff}');
            parts.push((start..reference.end, Some(character)));
            position = reference.end;
            copied = position;
        }
    }
    parts.push((copied..value.len(), None));
    parts
}

/// Encodes an attribute the way Okapi's HTML parser rewrites it.
fn encode(value: &str, output: &mut String) {
    for c in value.chars() {
        let special = matches!(c, '<' | '>' | '&' | '"') || c > '\u{7f}';
        if !special {
            output.push(c);
        } else if let Some(name) = entities::name(c) {
            output.extend(["&", name, ";"]);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                output.push_str(&format!("&#{unit};"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{Parser, Token};

    fn show(input: &str) -> String {
        let mut parser = Parser::new(input);
        let Some(Token::Tag(tag)) = parser.next() else {
            panic!("no tag")
        };
        let tag = StartTag::new(input, tag, &parser.attributes);
        tag.show(true).text.into_owned()
    }

    #[test]
    fn quoted_tags_are_shown_as_written() {
        let tag = "<A  b='1' b=\"&#33;\" >";
        assert_eq!(show(tag), tag);
    }

    #[test]
    fn other_tags_are_rewritten() {
        assert_eq!(show("<Br Clear=all/>"), "<Br Clear=\"all\" />");
        assert_eq!(
            show("<a b=1 c b='&lt;é😀ł' d>"),
            "<a b=\"&lt;&eacute;&#55357;&#56832;&#322;\" c d>"
        );
    }
}
