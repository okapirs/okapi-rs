//! The title and other properties of a whole document, in `docProps/core.xml`.

use std::borrow::Cow;
use std::ops::Range;

use okapi_core::{ResourceId, TextFragment, TextUnit};

use crate::symbols::Symbols;
use crate::tokens::{Kind, Tokens};
use crate::xml::XmlError;

const TRANSLATABLE: [&str; 7] = [
    "dc:title",
    "dc:subject",
    "dc:creator",
    "dc:description",
    "cp:category",
    "cp:contentStatus",
    "cp:keywords",
];

/// Neither this nor anything in it is translated.
const EXCLUDED: &str = "cp:lastModifiedBy";

/// Goes through the tags as Okapi does. It takes `<dc:title/>` for a start without an end,
/// so there can be an empty unit for it, or only a missing number.
struct Extractor<'t, 's> {
    sink: &'s mut dyn FnMut(TextUnit<'_>),
    /// The place after a start tag that starts a unit unless its end tag comes next, and
    /// whether it has an end of its own.
    waiting: Option<(usize, bool)>,
    open: Vec<OpenUnit<'t>>,
    units: u32,
    /// Whether there was other markup since the last unit started or ended.
    in_markup: bool,
    in_text: bool,
}

struct OpenUnit<'t> {
    number: u32,
    text: Cow<'t, str>,
    span: Range<usize>,
    /// Whether it is after an empty tag, so that a merge cannot write it.
    is_outside: bool,
    /// Sections of CDATA in it, which are units of their own.
    sections: Vec<Range<usize>>,
}

impl Extractor<'_, '_> {
    fn start_waiting(&mut self) {
        let Some((place, is_outside)) = self.waiting.take() else {
            return;
        };
        self.units += 1;
        self.open.pop_if(|outer| outer.text.is_empty());
        self.open.push(OpenUnit {
            number: self.units,
            text: Cow::Borrowed(""),
            span: place..place,
            is_outside,
            sections: Vec::new(),
        });
        self.in_markup = false;
        self.in_text = true;
    }

    fn end(&mut self) {
        if let Some(unit) = self.open.pop() {
            // Like Okapi, this does not keep how line ends are written, even as references.
            let text = match unit.text.contains('\r') {
                true => unit.text.replace("\r\n", "\n").replace('\r', "\n").into(),
                false => unit.text,
            };
            let mut unit_span = unit.span;
            if unit.is_outside {
                unit_span.end = unit_span.start;
            }
            let mut sections = unit.sections;
            sections.retain(|section| section.end <= unit_span.end);
            let id = ResourceId::text_unit(unit.number);
            (self.sink)(TextUnit {
                foreign: sections,
                ..TextUnit::new(id, TextFragment::plain(text), unit_span)
            });
        }
    }

    /// Okapi makes a unit of its own from a CDATA section, even inside another unit.
    fn section(&mut self, text: Cow<'_, str>, span: Range<usize>) {
        self.units += 1;
        self.open.pop_if(|outer| outer.text.is_empty());
        if let Some((place, _)) = &mut self.waiting {
            *place = span.end;
        }
        if let Some(outer) = self.open.last_mut() {
            outer.sections.push(span.clone());
        }
        self.in_markup = false;
        (self.sink)(TextUnit {
            unit_type: Some(Cow::Borrowed("cdata")),
            ..TextUnit::new(
                ResourceId::text_unit(self.units),
                TextFragment::plain(text),
                span,
            )
        });
    }

    fn markup(&mut self) {
        if !self.in_markup {
            self.end();
            self.in_markup = true;
        }
    }
}

/// Calls `sink` with the properties that are texts.
pub(crate) fn extract(
    text: &str,
    symbols: &mut Symbols,
    sink: &mut dyn FnMut(TextUnit<'_>),
) -> Result<(), XmlError> {
    extract_elements(text, &TRANSLATABLE, symbols, sink)
}

/// Calls `sink` with the comments to the slides of a presentation.
pub(crate) fn extract_comments(
    text: &str,
    symbols: &mut Symbols,
    sink: &mut dyn FnMut(TextUnit<'_>),
) -> Result<(), XmlError> {
    extract_elements(text, &["p:text"], symbols, sink)
}

/// Calls `sink` with the texts of the elements with these names.
fn extract_elements(
    text: &str,
    names: &[&str],
    symbols: &mut Symbols,
    sink: &mut dyn FnMut(TextUnit<'_>),
) -> Result<(), XmlError> {
    let tokens = Tokens::new(text, symbols)?;
    let mut extractor = Extractor {
        sink,
        waiting: None,
        open: Vec::new(),
        units: 0,
        in_markup: false,
        in_text: false,
    };
    let mut excluded = 0;
    for token in 0..tokens.len() {
        let is_translatable = names.contains(&tokens.full_name(token));
        match tokens.kind(token) {
            Kind::Start => {
                if tokens.full_name(token) == EXCLUDED {
                    excluded = excluded.max(tokens.partner(token));
                }
                extractor.start_waiting();
                match is_translatable {
                    true => {
                        let is_empty = tokens.span(tokens.partner(token)).is_empty();
                        extractor.waiting = Some((tokens.span(token).end, is_empty));
                    }
                    false => extractor.markup(),
                }
            }
            Kind::End if tokens.span(token).is_empty() => {}
            Kind::End if is_translatable && extractor.waiting.is_none() => {
                extractor.end();
                extractor.in_markup = false;
                extractor.in_text = false;
            }
            Kind::End => {
                if is_translatable {
                    extractor.waiting = None;
                }
                extractor.markup();
            }
            Kind::Verbatim if token < excluded => extractor.markup(),
            Kind::Verbatim => {
                extractor.section(tokens.characters(token)?, tokens.span(token));
            }
            Kind::Text => {
                extractor.start_waiting();
                let is_text = extractor.in_text;
                match extractor.open.last_mut() {
                    Some(unit) if is_text => {
                        let text = tokens.characters(token)?;
                        match unit.text.is_empty() {
                            true => unit.text = text,
                            false => unit.text.to_mut().push_str(&text),
                        }
                        unit.span.end = tokens.span(token).end;
                    }
                    Some(_) => {}
                    None => extractor.markup(),
                }
            }
            Kind::Other => extractor.markup(),
        }
    }
    while !extractor.open.is_empty() {
        extractor.end();
    }
    Ok(())
}
