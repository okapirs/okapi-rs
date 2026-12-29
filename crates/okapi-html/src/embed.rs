//! Documents inside an XML document: what a subfilter gets to read, and how its changes
//! go back into the XML.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

use okapi_core::{Foreign, Replacement, ReplacementPart};

use crate::builder::TextPlace;
use crate::config::Config;
use crate::encode::{line_break, split_section_ends};
use crate::parser::{Parser, Token};
use crate::tag;
use crate::text::UNIT_MARKER;

/// Where a document is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Cdata,
    /// The text of an element, with the tags in it.
    Text,
    /// The value of an attribute. The quote around it, if it has one.
    Attribute(Option<u8>),
}

impl Kind {
    pub fn of(input: &str, span: &Range<usize>) -> Self {
        let before = &input.as_bytes()[..span.start];
        let is_cdata = before
            .last_chunk()
            .is_some_and(|start: &[u8; 9]| start.eq_ignore_ascii_case(b"<![CDATA["));
        match before.last() {
            _ if is_cdata => Self::Cdata,
            None | Some(b'>') => Self::Text,
            Some(&quote @ (b'"' | b'\'')) => Self::Attribute(Some(quote)),
            Some(_) => Self::Attribute(None),
        }
    }
}

/// A part of a document and where it is written in the XML around it.
#[derive(Debug, PartialEq, Eq)]
struct Piece<'a> {
    text: Cow<'a, str>,
    /// Where `text` is in the document.
    inner: Range<usize>,
    /// Where it is in the XML. As long as `inner` if `text` is written as it is.
    outer: Range<usize>,
    /// Where the tag begins that it is a part of.
    tag: Option<usize>,
}

impl Piece<'_> {
    /// Whether a place in `inner` can be found in `outer`.
    fn is_verbatim(&self) -> bool {
        self.inner.len() == self.outer.len()
    }
}

/// The text of an element for a subfilter. References are decoded, but tags are not. Okapi
/// does the same.
pub fn content<'a>(config: &Config, input: &'a str, place: &TextPlace) -> Cow<'a, str> {
    let text = &input[place.span.clone()];
    if place.foreign.is_empty() && !text.contains(['&', '\r']) {
        return Cow::Borrowed(text);
    }
    let pieces = text_pieces(config, input, place.span.clone(), &place.foreign).into_iter();
    Cow::Owned(pieces.map(|piece| piece.text).collect())
}

struct Pieces<'a> {
    source: &'a str,
    list: Vec<Piece<'a>>,
    length: usize,
}

impl<'a> Pieces<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            list: Vec::new(),
            length: 0,
        }
    }

    fn push(&mut self, text: Cow<'a, str>, outer: Range<usize>, tag: Option<usize>) {
        if text.is_empty() {
            return;
        }
        let start = self.length;
        self.length += text.len();
        self.list.push(Piece {
            text,
            inner: start..self.length,
            outer,
            tag,
        });
    }

    fn copy(&mut self, span: Range<usize>, tag: Option<usize>) {
        self.push(self.source[span.clone()].into(), span, tag);
    }

    /// Text, in which every line ends with a line feed only.
    fn lines(&mut self, span: Range<usize>) {
        let mut start = span.start;
        while let Some(found) = self.source[start..span.end].find('\r') {
            let at = start + found;
            self.copy(start..at, None);
            let is_pair = self.source[at + 1..span.end].starts_with('\n');
            start = at + 1 + usize::from(is_pair);
            self.push("\n".into(), at..start, None);
        }
        self.copy(start..span.end, None);
    }
}

fn text_pieces<'a>(
    config: &Config,
    input: &'a str,
    span: Range<usize>,
    foreign: &'a [Foreign],
) -> Vec<Piece<'a>> {
    let mut pieces = Pieces::new(input);
    let mut start = span.start;
    let mut rest = foreign;
    loop {
        // Attributes are inside a tag, and everything else is between tags.
        let is_attribute = |foreign: &Foreign| foreign.marker.starts_with(UNIT_MARKER);
        let next = rest.iter().position(|foreign| !is_attribute(foreign));
        let (attributes, others) = rest.split_at(next.unwrap_or(rest.len()));
        let end = others.first().map_or(span.end, |next| next.span.start);
        add_text(config, start..end, attributes, &mut pieces);
        let Some((next, others)) = others.split_first() else {
            return pieces.list;
        };
        pieces.push((&*next.marker).into(), next.span.clone(), None);
        start = next.span.end;
        rest = others;
    }
}

fn add_text<'a>(
    config: &Config,
    span: Range<usize>,
    attributes: &'a [Foreign],
    pieces: &mut Pieces<'a>,
) {
    let source = pieces.source;
    let place = |part: Range<usize>| span.start + part.start..span.start + part.end;
    let mut attributes = attributes.iter().peekable();
    for token in Parser::new(&source[span.clone()]) {
        match token {
            Token::Text(part) => pieces.lines(place(part)),
            Token::Reference(part, Some(c)) if !config.preserve_references => {
                let c = if c == '\r' { '\n' } else { c };
                pieces.push(c.to_string().into(), place(part), None);
            }
            Token::Reference(part, _) => pieces.copy(place(part), None),
            Token::Tag(tag) => {
                let Range { mut start, end } = place(tag.span());
                let tag = Some(start);
                while let Some(next) = attributes.next_if(|next| next.span.end <= end) {
                    pieces.copy(start..next.span.start, tag);
                    pieces.push((&*next.marker).into(), next.span.clone(), tag);
                    start = next.span.end;
                }
                pieces.copy(start..end, tag);
            }
        }
    }
}

fn attribute_pieces(input: &str, value: Range<usize>) -> Vec<Piece<'_>> {
    let mut pieces = Pieces::new(input);
    for (span, character) in tag::references(&input[value.clone()]) {
        let span = value.start + span.start..value.start + span.end;
        match character {
            Some(c) => pieces.push(c.to_string().into(), span, None),
            None => pieces.copy(span, None),
        }
    }
    pieces.list
}

/// Returns where `input` changes with a document in it, see
/// [`okapi_core::Embedding::replace`].
pub fn replace(
    config: &Config,
    input: &str,
    span: Range<usize>,
    foreign: &[Foreign],
    edits: &[(Range<usize>, String)],
) -> Vec<Replacement> {
    let kind = Kind::of(input, &span);
    let pieces = match kind {
        Kind::Cdata => {
            let mut pieces = Pieces::new(input);
            pieces.copy(span.clone(), None);
            pieces.list
        }
        Kind::Text => text_pieces(config, input, span.clone(), foreign),
        Kind::Attribute(_) => attribute_pieces(input, span.clone()),
    };
    let line_break = line_break(input);
    let changes = edits.iter().map(|(range, text)| {
        let first = pieces.partition_point(|piece| piece.inner.end <= range.start);
        let after = pieces[first..].partition_point(|piece| piece.inner.start < range.end);
        let touched = &pieces[first..first + after];
        let start = match pieces.get(first) {
            Some(piece) if piece.is_verbatim() => {
                piece.outer.start + (range.start - piece.inner.start)
            }
            Some(piece) => piece.outer.start,
            None => span.end,
        };
        let end = match touched.last() {
            Some(last) if last.is_verbatim() && range.end < last.inner.end => {
                last.outer.start + (range.end - last.inner.start)
            }
            Some(last) => last.outer.end,
            None => start,
        };
        let mut output = String::with_capacity(text.len());
        match kind {
            Kind::Cdata => output.push_str(text),
            Kind::Text => encode_text(text, touched, line_break, &mut output),
            Kind::Attribute(quote) => encode(text, Some(quote.unwrap_or(b'"')), &mut output),
        }
        (start..end, output)
    });
    let changes: Vec<_> = changes.collect();
    // Some have to be seen as a whole.
    let whole = |changes| apply(input, span.clone(), changes);
    let text = match kind {
        Kind::Text | Kind::Attribute(Some(_)) => {
            let changes = changes.into_iter();
            return changes
                .map(|(span, text)| with_foreign(span, text, foreign))
                .collect();
        }
        Kind::Cdata => split_section_ends(&whole(changes)).into_owned(),
        Kind::Attribute(None) => format!("\"{}\"", whole(changes)),
    };
    let content = vec![ReplacementPart::Text(text)];
    vec![Replacement { span, content }]
}

fn apply(input: &str, span: Range<usize>, changes: Vec<(Range<usize>, String)>) -> String {
    let mut output = String::with_capacity(span.len());
    let mut copied = span.start;
    for (place, text) in changes {
        output.push_str(&input[copied..place.start]);
        output.push_str(&text);
        copied = place.end;
    }
    output.push_str(&input[copied..span.end]);
    output
}

/// Puts parts of the outer document that are inside `span` where their markers are in
/// `text`, and those without one after it.
fn with_foreign(span: Range<usize>, text: String, foreign: &[Foreign]) -> Replacement {
    let first = foreign.partition_point(|foreign| foreign.span.start < span.start);
    let foreign = &foreign[first..];
    let inside = foreign.partition_point(|foreign| foreign.span.end <= span.end);
    let foreign = &foreign[..inside];
    let mut content = Vec::new();
    let mut found = HashSet::new();
    let markers = foreign.iter().map(|foreign| (&*foreign.marker, foreign));
    let markers: HashMap<_, _> = markers.collect();
    let mut copied = 0;
    if !foreign.is_empty() {
        for (start, _) in text.match_indices("[#$") {
            let name = &text[start + 3..];
            let length = name.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            let end = start + 3 + length.unwrap_or(name.len());
            if text[end..].starts_with(']')
                && let Some(foreign) = markers.get(&text[start..=end])
            {
                content.push(ReplacementPart::Text(text[copied..start].to_owned()));
                content.push(ReplacementPart::Copy(foreign.span.clone()));
                found.insert(foreign.span.start);
                copied = end + 1;
            }
        }
    }
    content.push(ReplacementPart::Text(match copied {
        0 => text,
        _ => text[copied..].to_owned(),
    }));
    // An attribute cannot be without its tag.
    let lost = foreign.iter().filter(|foreign| {
        !foreign.marker.starts_with(UNIT_MARKER) && !found.contains(&foreign.span.start)
    });
    content.extend(lost.map(|foreign| ReplacementPart::Copy(foreign.span.clone())));
    Replacement { span, content }
}

/// Writes text of the inner document that replaces `touched`. Tags of the outer document
/// remain tags, which Okapi turns into text.
fn encode_text(text: &str, touched: &[Piece<'_>], line_break: &str, output: &mut String) {
    if touched.iter().all(|piece| piece.tag.is_none()) {
        return encode_lines(text, line_break, output);
    }
    if touched.iter().all(|piece| piece.tag.is_some()) {
        // Something inside a tag, such as an attribute, or nothing but tags.
        return output.push_str(text);
    }
    let mut tags = Tags::new(touched);
    let mut copied = 0;
    for token in Parser::new(text) {
        let Token::Tag(tag) = token else { continue };
        if tags.is_outer(&text[tag.span()]) {
            encode_lines(&text[copied..tag.start], line_break, output);
            output.push_str(&text[tag.span()]);
            copied = tag.end;
        }
    }
    encode_lines(&text[copied..], line_break, output);
}

/// Tells the tags of the outer document from those that are written with references and
/// belong to the inner one.
struct Tags {
    /// By their shape, whether each is of the outer document. The last one stays.
    known: HashMap<String, VecDeque<bool>>,
    /// For all others.
    default: bool,
}

impl Tags {
    fn new(touched: &[Piece<'_>]) -> Self {
        let text: String = touched.iter().map(|piece| &*piece.text).collect();
        let start = touched[0].inner.start;
        let mut outer = touched
            .iter()
            .filter(|piece| piece.tag.is_some())
            .map(|piece| piece.inner.start - start)
            .peekable();
        let mut known: HashMap<_, VecDeque<_>> = HashMap::new();
        let mut default = true;
        for token in Parser::new(&text) {
            let Token::Tag(tag) = token else { continue };
            while outer.next_if(|&outer| outer < tag.start).is_some() {}
            let is_outer = outer.peek() == Some(&tag.start);
            default &= is_outer;
            let same = known.entry(shape(&text[tag.span()])).or_default();
            same.push_back(is_outer);
        }
        Self { known, default }
    }

    fn is_outer(&mut self, tag: &str) -> bool {
        let Some(same) = self.known.get_mut(&shape(tag)) else {
            return self.default;
        };
        let first = same.front().copied();
        if same.len() > 1 {
            same.pop_front();
        }
        first.unwrap_or(self.default)
    }
}

/// A tag without the values of its attributes, as the inner document may change those.
fn shape(tag: &str) -> String {
    let mut quote = None;
    let outside = tag.chars().filter(|&c| match quote {
        Some(open) => {
            if c == open {
                quote = None;
            }
            false
        }
        None => {
            if matches!(c, '"' | '\'') {
                quote = Some(c);
            }
            true
        }
    });
    outside.collect()
}

fn encode_lines(text: &str, line_break: &str, output: &mut String) {
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            output.push_str(line_break);
        }
        encode(line, None, output);
    }
}

fn encode(text: &str, quote: Option<u8>, output: &mut String) {
    for c in text.chars() {
        match c {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' if quote == Some(b'"') => output.push_str("&quot;"),
            '\'' if quote == Some(b'\'') => output.push_str("&apos;"),
            // An attribute would lose them otherwise.
            '\n' if quote.is_some() => output.push_str("&#10;"),
            '\r' => output.push_str("&#13;"),
            '\t' if quote.is_some() => output.push_str("&#9;"),
            _ => output.push(c),
        }
    }
}
