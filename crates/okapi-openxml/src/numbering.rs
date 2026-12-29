//! The texts of numbered lists, such as `Chapter %1`, in `word/numbering.xml`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use okapi_core::{Code, CodeFinder, ResourceId, TextFragment, TextUnit};

use crate::codes::protect;
use crate::symbols::{Symbol, Symbols};
use crate::tokens::{Kind, Tokens, children};
use crate::units::{PlacedUnit, UnitPlace};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

/// The type that Okapi gives the number in the text of a list.
const NUMBER_TYPE: &str = "x-level-number;";

/// The list that a paragraph or a style belongs to, and its level in it. What is not there
/// comes from the style.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) struct ListLevel {
    list: Option<Symbol>,
    level: Option<Symbol>,
}

impl ListLevel {
    /// What the `<w:numPr>` in the properties that start at `properties` says.
    pub fn of(tokens: &Tokens<'_>, properties: usize, symbols: &mut Symbols) -> Result<Self> {
        let mut children = children(tokens, properties);
        let Some(start) = children.find(|&child| tokens.starts(child, "numPr")) else {
            return Ok(Self::default());
        };
        let mut value = |name| {
            let mut inside = start + 1..tokens.partner(start);
            let element = inside.find(|&token| tokens.starts(token, name));
            let value = element
                .map(|token| attribute(tokens, token, "val"))
                .transpose()?;
            Ok(value.flatten().map(|value| symbols.symbol(&value)))
        };
        Ok(Self {
            list: value("numId")?,
            level: value("ilvl")?,
        })
    }

    pub fn or(self, inherited: Self) -> Self {
        Self {
            list: self.list.or(inherited.list),
            level: self.level.or(inherited.level),
        }
    }
}

/// What says which list a paragraph belongs to: its own properties, or else its style.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ParagraphList {
    pub style: Option<Symbol>,
    pub own: ListLevel,
}

/// The lists and levels that the paragraphs of a document have.
pub(crate) type UsedLevels = RefCell<HashSet<ListLevel>>;

/// The value of an attribute in the namespace of its element.
fn attribute(tokens: &Tokens<'_>, token: usize, name: &str) -> Result<Option<String>> {
    let value = tokens.attribute(token, tokens.namespace(token), name)?;
    Ok(value.map(|value| value.into_owned()))
}

/// Things in the order in which they are first there. The last one with a name counts.
struct Named<T> {
    places: HashMap<String, usize>,
    items: Vec<T>,
}

impl<T> Named<T> {
    fn new() -> Self {
        Self {
            places: HashMap::new(),
            items: Vec::new(),
        }
    }

    fn insert(&mut self, name: String, item: T) {
        match self.places.get(&name) {
            Some(&place) => self.items[place] = item,
            None => {
                self.places.insert(name, self.items.len());
                self.items.push(item);
            }
        }
    }

    fn get(&self, name: &str) -> Option<&T> {
        self.places.get(name).map(|&place| &self.items[place])
    }
}

/// The start of the text of each level, if it has one.
type Levels = Named<Option<usize>>;

struct List {
    /// The definition that it is based on.
    definition: Option<String>,
    /// The levels that it changes.
    levels: Levels,
}

/// Reads the levels in the element that starts at `start`, each of which has this name.
fn read_levels(tokens: &Tokens<'_>, start: usize, name: &str) -> Result<Levels> {
    let mut levels = Named::new();
    let mut count = 0;
    let mut token = start + 1;
    while token < tokens.partner(start) {
        if tokens.starts(token, name) {
            let end = tokens.partner(token);
            let id = attribute(tokens, token, "ilvl")?.unwrap_or_else(|| count.to_string());
            let text = (token..end).rfind(|&token| tokens.starts(token, "lvlText"));
            levels.insert(id, text);
            count += 1;
            token = end;
        }
        token += 1;
    }
    Ok(levels)
}

/// Calls `sink` with the texts of the levels in `used`. The identifiers start with `id`.
pub(crate) fn extract(
    tokens: &Tokens<'_>,
    symbols: &Symbols,
    id: &str,
    used: &HashSet<ListLevel>,
    finder: Option<&CodeFinder>,
    sink: &mut dyn FnMut(PlacedUnit<'_>),
) -> Result<()> {
    let mut definitions: Named<Levels> = Named::new();
    let mut lists: Named<List> = Named::new();
    let mut token = 0;
    while token < tokens.len() {
        if tokens.kind(token) == Kind::Start {
            match tokens.local(token) {
                "abstractNum" => {
                    let id = attribute(tokens, token, "abstractNumId")?.unwrap_or_default();
                    definitions.insert(id, read_levels(tokens, token, "lvl")?);
                    token = tokens.partner(token);
                }
                "num" => {
                    let id = attribute(tokens, token, "numId")?.unwrap_or_default();
                    let mut inside = token..tokens.partner(token);
                    let definition = inside.rfind(|&token| tokens.starts(token, "abstractNumId"));
                    let definition = definition.map(|token| attribute(tokens, token, "val"));
                    let list = List {
                        definition: definition.transpose()?.flatten(),
                        levels: read_levels(tokens, token, "lvlOverride")?,
                    };
                    lists.insert(id, list);
                    token = tokens.partner(token);
                }
                "numPicBullet" | "numIdMacAtCleanup" => token = tokens.partner(token),
                _ => {}
            }
        }
        token += 1;
    }

    let text_of = |used: &ListLevel| {
        let list = lists.get(symbols.text(used.list?))?;
        let level = used.level.map_or("0", |level| symbols.text(level));
        let own = list.levels.get(level).copied().flatten();
        own.or_else(|| {
            let definition = definitions.get(list.definition.as_deref()?)?;
            definition.get(level).copied().flatten()
        })
    };
    let used: HashSet<usize> = used.iter().filter_map(text_of).collect();
    let levels = definitions.items.iter();
    let levels = levels.chain(lists.items.iter().map(|list| &list.levels));
    let texts = levels.flat_map(|levels| levels.items.iter().copied().flatten());
    let mut number = 0;
    for token in texts.filter(|text| used.contains(text)) {
        let namespace = tokens.namespace(token);
        let mut attributes = tokens.attributes(token);
        let value = attributes.find(|attribute| {
            let attribute = attribute.as_ref();
            attribute.map_or(true, |a| a.local == "val" && a.namespace == namespace)
        });
        let Some(value) = value.transpose()?.filter(|value| !value.value.is_empty()) else {
            continue;
        };
        number += 1;
        let text = with_numbers(&value.value);
        let text = finder
            .and_then(|finder| protect(finder, &text))
            .map_or(text, |(text, _)| text);
        let id = ResourceId::named(format!("{id}-tu{number}"));
        sink(PlacedUnit {
            unit: TextUnit {
                preserve_whitespace: false,
                ..TextUnit::new(id, text, tokens.span(token))
            },
            place: UnitPlace::Attribute {
                span: value.span,
                is_name: false,
            },
            depth: 0,
        });
    }
    Ok(())
}

/// A text with a code for each number of a level, such as `%1`.
fn with_numbers(value: &str) -> TextFragment<'static> {
    let mut text = String::new();
    let mut codes = Vec::new();
    let mut rest = value;
    while let Some(Range { start, end }) = next_number(rest) {
        text.push_str(&rest[..start]);
        let data = rest[start..end].to_owned();
        codes.push(Code {
            id: codes.len() as u32 + 1,
            ..Code::placeholder(text.len(), NUMBER_TYPE, data)
        });
        rest = &rest[end..];
    }
    text.push_str(rest);
    TextFragment {
        text: text.into(),
        codes,
    }
}

fn next_number(text: &str) -> Option<Range<usize>> {
    let digits = text.as_bytes().windows(2);
    let mut pairs = digits.enumerate();
    let (start, _) = pairs.find(|(_, pair)| pair[0] == b'%' && pair[1].is_ascii_digit())?;
    Some(start..start + 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_codes() {
        let text = with_numbers("Część %1.%2%: 5%");
        assert_eq!(text.text, "Część .%: 5%");
        let codes = text
            .codes
            .iter()
            .map(|code| (code.offset, code.id, &*code.data));
        assert_eq!(codes.collect::<Vec<_>>(), [(9, 1, "%1"), (10, 2, "%2")]);
    }
}
