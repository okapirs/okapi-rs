//! The strings of worksheets: those that all of them share, and those in single cells.

use std::borrow::Cow;

use okapi_core::{CodeFinder, ResourceId, TextFragment, TextUnit};
use quick_xml::Reader;
use quick_xml::events::Event;

use crate::block::{Chunk, Optimisation};
use crate::codes::protect;
use crate::config::WordConfig;
use crate::palette::Palette;
use crate::parser::{Mode, Parser, TextStyles, characters_in};
use crate::symbols::{Namespace, Symbols};
use crate::tokens::{Tokens, children};
use crate::units::{PlacedUnit, UnitPlace, units_of};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

/// How to read strings.
#[derive(Clone, Copy)]
pub(crate) struct Rules<'r> {
    pub config: &'r WordConfig,
    pub palette: &'r Palette,
    pub finder: Option<&'r CodeFinder>,
    /// Whether to note how each unit is written.
    pub is_merge: bool,
    /// Whether a string with runs has its codes even if nothing else is left of it.
    pub keeps_codes: bool,
}

/// A part with strings. It can be large, so it is read one string at a time.
pub(crate) struct Strings<'t> {
    text: &'t str,
    prefixes: Vec<(&'t str, Namespace)>,
    /// The whole part, if a prefix is declared inside of it.
    whole: Option<Tokens<'t>>,
}

/// Where the strings start in the part with those of all worksheets.
pub(crate) fn places(text: &str) -> Result<Vec<u32>> {
    let mut reader = Reader::from_str(text);
    let mut places = Vec::new();
    let mut depth = 0_usize;
    loop {
        let start = reader.buffer_position();
        let event = reader.read_event();
        let at = reader.buffer_position() as usize;
        let fail = |message| (at.min(text.len()), message);
        match event.map_err(|error| fail(error.to_string()))? {
            Event::Start(tag) if tag.local_name().as_ref() == b"si" => {
                places.push(start as u32);
                let end = reader.read_to_end(tag.name());
                end.map_err(|error| fail(error.to_string()))?;
            }
            Event::Empty(tag) if tag.local_name().as_ref() == b"si" => places.push(start as u32),
            Event::Start(_) => depth += 1,
            // The parser refuses an end without a start.
            Event::End(_) => depth -= 1,
            Event::Eof if depth == 0 => return Ok(places),
            Event::Eof => return Err(fail("the document ends too early".to_owned())),
            _ => {}
        }
    }
}

impl<'t> Strings<'t> {
    /// `text` is the XML of the part that the strings are in.
    pub fn new(text: &'t str, symbols: &mut Symbols) -> Result<Self> {
        Ok(Self {
            text,
            prefixes: Tokens::prefixes_of_root(text, symbols)?,
            whole: None,
        })
    }

    /// The unit for the string in the element at a byte of the part, or nothing if it has no
    /// text. If all of it is hidden or in codes, the unit is empty.
    pub fn unit(
        &mut self,
        at: u32,
        id: &str,
        symbols: &mut Symbols,
        rules: Rules<'_>,
    ) -> Result<Option<TextUnit<'t>>> {
        self.read(at, symbols, |tokens, start, symbols| {
            let unit = unit_of(tokens, start, id, symbols, rules)?;
            Ok(unit.map(|placed| placed.unit))
        })
    }

    /// The whole text of the string in the element at a byte of the part, also what is not
    /// translated.
    pub fn text(&mut self, at: u32, symbols: &mut Symbols) -> Result<Cow<'t, str>> {
        self.read(at, symbols, |tokens, start, _| {
            if tokens.local(start) == "v" {
                return characters_in(tokens, start);
            }
            let runs = children(tokens, start).filter(|&child| tokens.local(child) == "r");
            let mut texts: Vec<_> = runs.flat_map(|run| children(tokens, run)).collect();
            texts.extend(children(tokens, start));
            texts.retain(|&text| tokens.local(text) == "t");
            texts.sort_unstable();
            joined(tokens, texts.into_iter())
        })
    }

    /// Whether the string in the element at a byte of the part has runs, which can have a
    /// formatting of their own.
    pub fn has_runs(&mut self, at: u32, symbols: &mut Symbols) -> Result<bool> {
        self.read(at, symbols, |tokens, start, _| Ok(has_runs(tokens, start)))
    }

    /// Calls `read` with the tokens around the string in the element at a byte of the part, and
    /// the one that it starts with.
    pub fn read<R>(
        &mut self,
        at: u32,
        symbols: &mut Symbols,
        read: impl FnOnce(&Tokens<'t>, usize, &mut Symbols) -> Result<R>,
    ) -> Result<R> {
        let at = at as usize;
        if self.whole.is_none() {
            match Tokens::of_element(self.text, at, &self.prefixes, symbols) {
                Ok(tokens) => return read(&tokens, 0, symbols),
                // If the string is not to blame, a prefix is declared near it.
                Err(_) => self.whole = Some(Tokens::new(self.text, symbols)?),
            }
        }
        let found = self.whole.as_ref().and_then(|tokens| {
            let start = tokens.element_at(at)?;
            Some((tokens, start))
        });
        let (tokens, start) = found.ok_or_else(|| (at, "there is no string".to_owned()))?;
        read(tokens, start, symbols)
    }
}

/// The unit for the string in the element that starts at `start`, or nothing if it has no text.
/// If all of it is hidden or in codes, the unit is empty.
pub(crate) fn unit_of<'t>(
    tokens: &Tokens<'t>,
    start: usize,
    id: &str,
    symbols: &mut Symbols,
    rules: Rules<'_>,
) -> Result<Option<PlacedUnit<'t>>> {
    let span = tokens.bytes(&(start..tokens.partner(start) + 1));
    if has_runs(tokens, start) {
        let mode = Mode {
            styles: TextStyles::None,
            optimisation: Optimisation::None,
        };
        let mut parser = Parser::new(tokens, symbols, rules.config, false, rules.is_merge);
        parser.palette = Some(rules.palette);
        let block = parser.string(start, mode)?;
        let has_runs = block
            .chunks
            .iter()
            .any(|chunk| matches!(chunk, Chunk::Run(_)));
        let mut units = Vec::new();
        units_of(
            block,
            id,
            &span,
            0,
            rules.keeps_codes,
            rules.finder,
            &mut units,
        );
        let unit = units.into_iter().next();
        let unit = unit.filter(|PlacedUnit { unit, .. }| {
            let TextFragment { text, codes } = &unit.source;
            !text.is_empty() || (rules.keeps_codes && !codes.is_empty())
        });
        return Ok(unit.or_else(|| {
            let text = TextFragment::plain("");
            has_runs.then(|| PlacedUnit {
                unit: TextUnit::new(ResourceId::named(id), text, span),
                place: UnitPlace::Plain(start),
                depth: 0,
            })
        }));
    }
    plain_unit(tokens, start, id, rules.finder)
}

/// Whether text is directly in an element for text, not in a run.
pub(crate) fn has_plain_text(tokens: &Tokens<'_>, start: usize) -> bool {
    children(tokens, start).any(|child| tokens.local(child) == "t")
}

/// Whether there are runs in an element for text.
pub(crate) fn has_runs(tokens: &Tokens<'_>, start: usize) -> bool {
    children(tokens, start).any(|child| tokens.local(child) == "r")
}

/// Whether an element has its text directly in it, as the value of a cell or in a chart.
pub(crate) fn is_text_itself(tokens: &Tokens<'_>, start: usize) -> bool {
    matches!(tokens.local(start), "v" | "formatCode")
}

/// The unit for an element whose text is not in runs, or nothing if it has none.
pub(crate) fn plain_unit<'t>(
    tokens: &Tokens<'t>,
    start: usize,
    id: &str,
    finder: Option<&CodeFinder>,
) -> Result<Option<PlacedUnit<'t>>> {
    let span = tokens.bytes(&(start..tokens.partner(start) + 1));
    let text = match is_text_itself(tokens, start) {
        true => characters_in(tokens, start)?,
        false => joined(
            tokens,
            children(tokens, start).filter(|&child| tokens.local(child) == "t"),
        )?,
    };
    if text.is_empty() {
        return Ok(None);
    }
    let text = TextFragment::plain(text);
    let protected = finder.and_then(|finder| protect(finder, &text));
    let text = protected.map_or(text, |(text, _)| text);
    Ok(Some(PlacedUnit {
        unit: TextUnit::new(ResourceId::named(id), text, span),
        place: UnitPlace::Plain(start),
        depth: 0,
    }))
}

/// The text of all `elements` together.
fn joined<'t>(tokens: &Tokens<'t>, elements: impl Iterator<Item = usize>) -> Result<Cow<'t, str>> {
    let mut all = Cow::Borrowed("");
    for element in elements {
        let text = characters_in(tokens, element)?;
        match all.is_empty() {
            true => all = text,
            false => all.to_mut().push_str(&text),
        }
    }
    Ok(all)
}
