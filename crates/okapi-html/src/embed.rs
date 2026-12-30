//! Documents inside an XML document: what a subfilter gets to read, and how its changes
//! go back into the XML.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::rc::Rc;

use okapi_core::{Foreign, Place, Replacement, ReplacementPart, Site};

use crate::config::Config;
use crate::encode::{
    References, SECTION_END, SECTION_START, is_xml_character, line_break, reference,
    split_section_ends,
};
use crate::names::Names;
use crate::parser::{Parser, TagKind, Token, is_xml_name};
use crate::text::UNIT_MARKER;
use crate::{balance, entities, tag};

/// A part of a document and where it is written in the XML around it.
#[derive(Debug, PartialEq, Eq)]
struct Piece<'a> {
    text: Cow<'a, str>,
    /// Where `text` is in the document.
    inner: Range<usize>,
    /// Where it is in the XML.
    outer: Range<usize>,
    /// The tag that it is a part of.
    tag: Option<TagId>,
    kind: PieceKind,
}

/// A tag of the XML around the document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TagId {
    /// Where it begins in the XML.
    start: usize,
    kind: TagKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PieceKind {
    /// Written in the XML as it is, so any place in it can be found there.
    Verbatim,
    /// A character that the XML has another way of writing for.
    Character,
    /// It stands for something that does not belong to the document.
    Marker,
}

impl Piece<'_> {
    fn is_verbatim(&self) -> bool {
        self.kind == PieceKind::Verbatim
    }
}

/// The text of an element for a subfilter. References are decoded, but tags are not. Okapi
/// does the same.
pub fn content<'a>(config: &Config, input: &'a str, site: &Site) -> Cow<'a, str> {
    let text = &input[site.span.clone()];
    if site.foreign.is_empty() && !text.contains(['&', '\r']) {
        return Cow::Borrowed(text);
    }
    let pieces = text_pieces(config, input, site).into_iter();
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

    fn push(
        &mut self,
        kind: PieceKind,
        text: Cow<'a, str>,
        outer: Range<usize>,
        tag: Option<TagId>,
    ) {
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
            kind,
        });
    }

    fn marker(&mut self, foreign: &'a Foreign, tag: Option<TagId>) {
        let marker = (&*foreign.marker).into();
        self.push(PieceKind::Marker, marker, foreign.span.clone(), tag);
    }

    fn copy(&mut self, span: Range<usize>, tag: Option<TagId>) {
        let text = self.source[span.clone()].into();
        self.push(PieceKind::Verbatim, text, span, tag);
    }

    fn character(&mut self, c: char, outer: Range<usize>) {
        self.push(PieceKind::Character, c.to_string().into(), outer, None);
    }

    /// Text, in which every line ends with a line feed only.
    fn lines(&mut self, span: Range<usize>) {
        let mut start = span.start;
        while let Some(found) = self.source[start..span.end].find('\r') {
            let at = start + found;
            self.copy(start..at, None);
            let is_pair = self.source[at + 1..span.end].starts_with('\n');
            start = at + 1 + usize::from(is_pair);
            self.character('\n', at..start);
        }
        self.copy(start..span.end, None);
    }
}

fn text_pieces<'a>(config: &Config, input: &'a str, site: &'a Site) -> Vec<Piece<'a>> {
    let mut pieces = Pieces::new(input);
    let mut start = site.span.start;
    let mut rest = &*site.foreign;
    loop {
        // Attributes are inside a tag, and everything else is between tags.
        let is_attribute = |foreign: &Foreign| foreign.marker.starts_with(UNIT_MARKER);
        let next = rest.iter().position(|foreign| !is_attribute(foreign));
        let (attributes, others) = rest.split_at(next.unwrap_or(rest.len()));
        let end = others.first().map_or(site.span.end, |next| next.span.start);
        add_text(config, start..end, attributes, &mut pieces);
        let Some((next, others)) = others.split_first() else {
            return pieces.list;
        };
        pieces.marker(next, None);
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
    for token in Parser::new(&source[span.clone()]).for_xml(true) {
        match token {
            Token::Text(part) => pieces.lines(place(part)),
            Token::Reference(part, Some(c)) if !config.preserve_references => {
                let c = if c == '\r' { '\n' } else { c };
                pieces.character(c, place(part));
            }
            Token::Reference(part, _) => pieces.copy(place(part), None),
            Token::Tag(tag) => {
                let Range { mut start, end } = place(tag.span());
                let kind = tag.kind;
                let tag = Some(TagId { start, kind });
                while let Some(next) = attributes.next_if(|next| next.span.end <= end) {
                    pieces.copy(start..next.span.start, tag);
                    pieces.marker(next, tag);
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
            Some(c) => pieces.character(c, span),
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
    site: &Site,
    content: &str,
    is_for_xml: bool,
    edits: &[Replacement],
) -> (Vec<Replacement>, Vec<Range<usize>>) {
    let span = site.span.clone();
    let pieces = match site.place {
        Place::Verbatim => {
            // Seen as a whole, as an end of the section can come from two edits.
            let text = apply(content, 0..content.len(), edits);
            let text = split_section_ends(&text).into_owned();
            return (vec![whole(span, text)], Vec::new());
        }
        Place::Content => text_pieces(config, input, site),
        Place::Quoted | Place::Unquoted => attribute_pieces(input, span.clone()),
    };
    let writer = Writer {
        input,
        content,
        section_limits: section_limits(content, &pieces),
        site,
        references: references(&pieces),
        tags: element_tags(input, &pieces),
        tag_spans: tag_spans(&pieces).map(|(_, span)| span).collect(),
        pieces,
        keep_references: config.preserve_references && site.place == Place::Content,
        line_break: line_break(input),
        quote: match site.place {
            Place::Quoted => Some(input.as_bytes()[span.start - 1]),
            Place::Unquoted => Some(b'"'),
            Place::Content | Place::Verbatim => None,
        },
        is_for_xml,
        own_tags: OnceCell::new(),
    };
    let mut changes = Vec::with_capacity(edits.len());
    let mut left_out = Vec::new();
    // A mark can stand for a large part of the XML, so a short translation can ask for any
    // amount. The merge fails if there is this much.
    let mut room = input.len().saturating_mul(11).max(20_000_000);
    let mut rest = edits;
    while !rest.is_empty() {
        // Those in one tag or next to each other can only be checked together.
        let (count, whole) = writer.connected(rest);
        let (edits, others) = rest.split_at(count);
        rest = others;
        let (first, first_out) = (changes.len(), left_out.len());
        for edit in edits {
            match writer.replacement(edit) {
                Some(change) => changes.push(change),
                None => left_out.push(edit.span.clone()),
            }
        }
        let copied = changes[first..].iter().flat_map(|change| &change.content);
        let sizes = copied.map(|part| match part {
            ReplacementPart::Copy(span) => span.len(),
            ReplacementPart::Text(_) => 0,
        });
        room = room.saturating_sub(sizes.sum());
        if site.place == Place::Content && room > 0 && !writer.is_allowed(whole, &changes[first..])
        {
            changes.truncate(first);
            left_out.truncate(first_out);
            left_out.extend(edits.iter().map(|edit| edit.span.clone()));
        }
    }
    if site.place != Place::Unquoted {
        return (changes, left_out);
    }
    // Nothing between the quotes can be one, which it could without them.
    let value = apply(input, span.clone(), &changes).replace('"', "&quot;");
    (vec![whole(span, format!("\"{value}\""))], left_out)
}

/// The references of a document in the XML that do not stand for a character.
fn references<'a>(pieces: &[Piece<'a>]) -> References<'a> {
    let mut references = References::default();
    for piece in pieces.iter().filter(|piece| piece.is_verbatim()) {
        if let (None | Some(TagKind::Start), Cow::Borrowed(text)) =
            (piece.tag.map(|tag| tag.kind), &piece.text)
        {
            references.add(text);
        }
    }
    references
}

/// The start or end tag of an element of the XML in the text of a document.
struct ElementTag<'a> {
    name: &'a str,
    is_start: bool,
    span: Range<usize>,
}

/// The tags of the XML in the text of a document, and where they are.
fn tag_spans(pieces: &[Piece<'_>]) -> impl Iterator<Item = (TagKind, Range<usize>)> {
    // A tag can have marks in it.
    let tags = pieces.chunk_by(|a, b| a.tag.is_some() && a.tag == b.tag);
    tags.filter_map(|tag| {
        let (first, last) = (tag.first()?, tag.last()?);
        Some((first.tag?.kind, first.outer.start..last.outer.end))
    })
}

fn section_limits(content: &str, pieces: &[Piece<'_>]) -> Vec<(usize, bool)> {
    let is_known = |at: usize| {
        let piece = pieces.partition_point(|piece| piece.inner.end <= at);
        let tag = pieces.get(piece).and_then(|piece| piece.tag);
        (at, tag.is_some_and(|tag| tag.kind == TagKind::Cdata))
    };
    let places = |limit: &str| {
        let places = content.match_indices(limit);
        places.map(|(at, _)| is_known(at)).collect::<Vec<_>>()
    };
    let mut limits = [places(SECTION_START), places(SECTION_END)].concat();
    limits.sort_unstable();
    limits
}

fn element_tags<'a>(input: &'a str, pieces: &[Piece<'_>]) -> Vec<ElementTag<'a>> {
    let tags = tag_spans(pieces).filter_map(|(kind, span)| {
        let is_start = match kind {
            TagKind::Start => true,
            TagKind::End => false,
            _ => return None,
        };
        let text = &input[span.clone()];
        let name = text.trim_start_matches(['<', '/']);
        let name = &name[..name.find(|c| !is_xml_name(c)).unwrap_or(name.len())];
        (!is_start || !text.ends_with("/>")).then_some(ElementTag {
            name,
            is_start,
            span,
        })
    });
    tags.collect()
}

/// The names of tags whose partners are missing. A text can only take the place of one with
/// the same.
#[derive(Default, PartialEq, Eq)]
struct Unmatched<'a> {
    /// Those without a start, and whether they are inside an element that has one.
    ends: Vec<(&'a str, bool)>,
    starts: Vec<&'a str>,
}

impl<'a> Unmatched<'a> {
    fn among(tags: impl IntoIterator<Item = &'a ElementTag<'a>>) -> Self {
        let mut unmatched = Self::default();
        for tag in tags {
            if tag.is_start {
                unmatched.starts.push(tag.name);
            } else if unmatched.starts.pop_if(|name| *name == tag.name).is_none() {
                let is_inside = !unmatched.starts.is_empty();
                unmatched.ends.push((tag.name, is_inside));
            }
        }
        unmatched
    }
}

fn whole(span: Range<usize>, text: String) -> Replacement {
    let content = vec![ReplacementPart::Text(text)];
    Replacement { span, content }
}

/// A part of `document` with the changes in it.
fn apply(document: &str, span: Range<usize>, changes: &[Replacement]) -> String {
    let mut output = String::with_capacity(span.len());
    let mut copied = span.start;
    for change in changes {
        output.push_str(&document[copied..change.span.start]);
        output.push_str(&change.text(document));
        copied = change.span.end;
    }
    output.push_str(&document[copied..span.end]);
    output
}

/// Writes changes of a document into the XML around it. What a change copies is copied from
/// the XML as well, so that its tags remain tags, which Okapi turns into text. All else is
/// text of the document, which is encoded.
struct Writer<'a> {
    /// The XML.
    input: &'a str,
    content: &'a str,
    site: &'a Site,
    pieces: Vec<Piece<'a>>,
    tags: Vec<ElementTag<'a>>,
    /// Where all tags are, not only those of elements.
    tag_spans: Vec<Range<usize>>,
    /// Where the document has the start or end of a CDATA section, and whether the XML has it
    /// there as well.
    section_limits: Vec<(usize, bool)>,
    references: References<'a>,
    /// Whether the document has references as they are in the XML.
    keep_references: bool,
    line_break: &'static str,
    /// The quote around the document.
    quote: Option<u8>,
    /// Whether the subfilter reads XML.
    is_for_xml: bool,
    /// Where the document has tags that the subfilter knows, so that it writes them as they are.
    own_tags: OnceCell<Vec<Range<usize>>>,
}

/// New text of the document.
struct NewText {
    text: String,
    around: Around,
}

/// What a text is in.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Around {
    /// The kind of the tag of the XML.
    tag: Option<TagKind>,
    /// The quote in that tag.
    quote: Option<u8>,
    /// Where the tag begins that the subfilter knows.
    own_tag: Option<usize>,
}

enum Part {
    Text(NewText),
    /// A part of the XML.
    Copy(Range<usize>),
}

impl Writer<'_> {
    /// Where the XML has a part of the document. A piece that is not written as it is can only
    /// be replaced as a whole.
    fn outer(&self, span: &Range<usize>) -> Range<usize> {
        let start = match self.pieces.get(self.piece_at(span.start)) {
            Some(piece) if piece.is_verbatim() => {
                piece.outer.start + (span.start - piece.inner.start)
            }
            Some(piece) => piece.outer.start,
            None => self.site.span.end,
        };
        if span.is_empty() {
            return start..start;
        }
        let end = match &self.pieces[self.piece_at(span.end - 1)] {
            piece if piece.is_verbatim() => piece.outer.start + (span.end - piece.inner.start),
            piece => piece.outer.end,
        };
        start..end
    }

    /// How many edits at the start of `edits` depend on each other, and the part of the XML
    /// that has them. No tag is only partly in it.
    fn connected(&self, edits: &[Replacement]) -> (usize, Range<usize>) {
        let whole = |edit: &Replacement| {
            let span = self.outer(&edit.span);
            let tag_around = |at| {
                let next = self.tag_spans.partition_point(|tag| tag.end <= at);
                let tag = self.tag_spans.get(next);
                tag.filter(|tag| tag.start < at).cloned()
            };
            let start = tag_around(span.start).map_or(span.start, |tag| tag.start);
            let end = tag_around(span.end).map_or(span.end, |tag| tag.end);
            start..end
        };
        let mut span = whole(&edits[0]);
        let mut count = 1;
        for edit in &edits[1..] {
            let next = whole(edit);
            if next.start > span.end {
                break;
            }
            span.end = span.end.max(next.end);
            count += 1;
        }
        (count, span)
    }

    /// Whether the XML can have `changes`, which are all in `span`. If it was not well-formed
    /// before, it can have any.
    fn is_allowed(&self, mut span: Range<usize>, changes: &[Replacement]) -> bool {
        // Text around it can become the end of a CDATA section.
        let (before, after) = (&self.input[..span.start], &self.input[span.end..]);
        span.start -= before
            .bytes()
            .rev()
            .take(2)
            .take_while(|&b| b == b']')
            .count();
        let is_end = |b: &u8| matches!(b, b']' | b'>');
        span.end += after.bytes().take(2).take_while(is_end).count();
        let changed = apply(self.input, span.clone(), changes);
        let old = balance::unmatched(&self.input[span]);
        old.is_none() || balance::unmatched(&changed) == old
    }

    /// Nothing if the XML would not be well-formed any more.
    fn replacement(&self, edit: &Replacement) -> Option<Replacement> {
        let mut parts = Vec::new();
        let Range { start, end } = self.outer(&edit.span);
        let first = self.pieces.get(self.piece_at(edit.span.start));
        if let Some(piece) = first.filter(|piece| !piece.is_verbatim())
            && !edit.span.is_empty()
        {
            // The part of it that is before the edit has to be written again.
            self.push_text(piece.inner.start..edit.span.start, &mut parts);
        }
        let mut copied = Vec::new();
        let mut at = edit.span.start;
        let mut sections = Sections::new(self.is_in_section(at));
        let own_tag_around = |at| match self.tag_spans.is_empty() {
            true => None,
            false => self.own_tag_around(at),
        };
        let first_quote = self.tag_around(at).and_then(|_| self.quote_before(at));
        for (index, part) in edit.content.iter().enumerate() {
            match part {
                ReplacementPart::Text(text) => {
                    let tag = self.tag_around(at).filter(|&tag| tag != TagKind::Cdata);
                    if tag.is_some() {
                        let quote = first_quote.or_else(|| self.quote_before(at));
                        let own_tag = own_tag_around(at);
                        push(
                            text,
                            Around {
                                tag,
                                quote,
                                own_tag,
                            },
                            &mut parts,
                        );
                    } else {
                        let next = edit.content.get(index + 1);
                        let is_section = next.is_some_and(|next| match next {
                            ReplacementPart::Copy(span) => self.is_in_section(span.start),
                            ReplacementPart::Text(_) => false,
                        });
                        sections.push(text, own_tag_around(at), is_section, &mut parts);
                    }
                }
                ReplacementPart::Copy(span) => {
                    self.copy(span.clone(), &mut parts);
                    if !span.is_empty() {
                        sections.in_section = self.is_in_section(span.end);
                        let limits = &self.section_limits;
                        let end = limits.partition_point(|&(at, _)| at < span.end);
                        if let Some(&(at, is_known)) = limits[..end].last()
                            && at >= span.start
                        {
                            sections.is_known = is_known;
                        }
                    }
                    copied.push(span.clone());
                    at = span.end;
                }
            }
        }
        if !edit.span.is_empty() {
            let last = &self.pieces[self.piece_at(edit.span.end - 1)];
            if !last.is_verbatim() {
                self.push_text(edit.span.end..last.inner.end, &mut parts);
            }
        }
        let mut known = Known::new(self, edit.span.clone(), copied);
        if !known.is_balanced(self.input, &parts) {
            return None;
        }
        let mut content = Vec::new();
        for part in parts {
            match part {
                Part::Text(text) => self.write(&text, &mut known, &mut content),
                Part::Copy(span) => content.push(ReplacementPart::Copy(span)),
            }
        }
        if known.lacks_tag {
            return None;
        }
        let tags = content.iter().filter_map(|part| match part {
            ReplacementPart::Copy(span) => Some(self.tags_in(span)),
            ReplacementPart::Text(_) => None,
        });
        if Unmatched::among(tags.flatten()) != Unmatched::among(self.tags_in(&(start..end))) {
            return None;
        }
        let content = self.with_foreign(start..end, content)?;
        Some(Replacement {
            span: start..end,
            content,
        })
    }

    /// Whether an edit of `span` keeps a part of a tag of the XML and replaces its start or end.
    /// The tag of the document that it is in can end earlier than the one of the XML.
    fn cuts_tag(&self, span: &Range<usize>, copied: &Spans) -> bool {
        let first = self.piece_at(span.start);
        let after = self.pieces[first..].partition_point(|piece| piece.inner.start < span.end);
        let after = first + after;
        let mut tags = self.pieces[first..after].chunk_by(|a, b| a.tag.is_some() && a.tag == b.tag);
        tags.any(|pieces| {
            let (piece, last) = (&pieces[0], &pieces[pieces.len() - 1]);
            let Some(tag) = piece.tag.filter(|tag| tag.kind != TagKind::Cdata) else {
                return false;
            };
            let (start, end) = (piece.inner.start, last.inner.end);
            let next = self.pieces.get(after).and_then(|next| next.tag);
            let begins_before = tag.start < piece.outer.start || start < span.start;
            let ends_after = end > span.end || (end == span.end && next == Some(tag));
            if begins_before && ends_after {
                return false;
            }
            let keeps_start = begins_before || copied.overlap(&(start..start + 1));
            let keeps_end = ends_after || copied.overlap(&(end - 1..end));
            let keeps_any = begins_before || ends_after || copied.overlap(&(start..end));
            keeps_any && !(keeps_start && keeps_end)
        })
    }

    /// The tags of the document that are neither text nor in another tag.
    fn own_tags(&self) -> &[Range<usize>] {
        self.own_tags.get_or_init(|| {
            let parser = Parser::new(self.content);
            let parser = parser.for_xml(self.is_for_xml).with_marks(true);
            let tags = parser.filter_map(|token| match token {
                Token::Tag(tag) => Some(tag.span()),
                _ => None,
            });
            tags.collect()
        })
    }

    /// Where the one begins that a place is in the middle of.
    fn own_tag_around(&self, at: usize) -> Option<usize> {
        let tags = self.own_tags();
        let next = tags.partition_point(|tag| tag.end <= at);
        let tag = tags.get(next).filter(|tag| tag.start < at)?;
        Some(tag.start)
    }

    fn is_own_tag(&self, span: &Range<usize>) -> bool {
        let tags = self.own_tags();
        let next = tags.partition_point(|tag| tag.start < span.start);
        tags.get(next) == Some(span)
    }

    /// The piece with the character at `at`.
    fn piece_at(&self, at: usize) -> usize {
        self.pieces.partition_point(|piece| piece.inner.end <= at)
    }

    /// The kind of the tag that both what is before a place and what is after it are in.
    fn tag_around(&self, at: usize) -> Option<TagKind> {
        let tag_at = |at| self.pieces.get(self.piece_at(at))?.tag;
        let tag = tag_at(at)?;
        (tag_at(at.checked_sub(1)?) == Some(tag)).then_some(tag.kind)
    }

    /// Whether a place in the document is in the text of a CDATA section.
    fn is_in_section(&self, at: usize) -> bool {
        self.tag_around(at) == Some(TagKind::Cdata)
    }

    /// The quote that a text at `at` in a tag is after.
    fn quote_before(&self, at: usize) -> Option<u8> {
        let before = self.content.as_bytes().get(at.checked_sub(1)?)?;
        matches!(before, b'"' | b'\'').then_some(*before)
    }

    /// Text of the document that the XML cannot be copied for.
    fn push_text(&self, span: Range<usize>, parts: &mut Vec<Part>) {
        let tag = self.tag_around(span.start);
        let around = Around {
            tag: tag.or_else(|| self.tag_around(span.end)),
            ..Around::default()
        };
        push(&self.content[span], around, parts);
    }

    /// Adds where a part of the document is in the XML, without anything else that is between.
    /// A piece that is not written as it is can only be copied as a whole.
    fn copy(&self, span: Range<usize>, parts: &mut Vec<Part>) {
        if span.is_empty() {
            return;
        }
        let Range { mut start, mut end } = span;
        let first = &self.pieces[self.piece_at(start)];
        if !first.is_verbatim() && first.inner.start < start {
            let after = end.min(first.inner.end);
            self.push_text(start..after, parts);
            start = after;
        }
        if start == end {
            return;
        }
        let last = &self.pieces[self.piece_at(end - 1)];
        let mut rest = end..end;
        if !last.is_verbatim() && end < last.inner.end {
            rest.start = start.max(last.inner.start);
            end = rest.start;
        }
        if start < end {
            let pieces = &self.pieces[self.piece_at(start)..=self.piece_at(end - 1)];
            for piece in pieces {
                let start = piece.outer.start + start.saturating_sub(piece.inner.start);
                let end = piece.outer.end - piece.inner.end.saturating_sub(end);
                match parts.last_mut() {
                    Some(Part::Copy(last)) if last.end == start => last.end = end,
                    _ => parts.push(Part::Copy(start..end)),
                }
            }
        }
        self.push_text(rest, parts);
    }

    /// Writes text with the parts of the XML that it names.
    fn write(&self, text: &NewText, known: &mut Known, output: &mut Vec<ReplacementPart>) {
        let found = known.names_in(text);
        let NewText { text, around } = text;
        let (tag, quote) = (around.tag, around.quote.or(self.quote));
        let mut copied = 0;
        let mut encoded = String::with_capacity(text.len());
        for (name, span) in found {
            self.encode(&text[copied..name.start], tag, quote, &mut encoded);
            output.push(ReplacementPart::Text(std::mem::take(&mut encoded)));
            output.push(ReplacementPart::Copy(span));
            copied = name.end;
        }
        self.encode(&text[copied..], tag, quote, &mut encoded);
        output.push(ReplacementPart::Text(encoded));
    }

    /// Adds the parts of the XML inside `span` that do not belong to the document and that
    /// `content` does not have. Nothing if there is no place for them.
    fn with_foreign(
        &self,
        span: Range<usize>,
        content: Vec<ReplacementPart>,
    ) -> Option<Vec<ReplacementPart>> {
        let foreign = &self.site.foreign;
        let first = foreign.partition_point(|foreign| foreign.span.start < span.start);
        let foreign = &foreign[first..];
        let inside = foreign.partition_point(|foreign| foreign.span.end <= span.end);
        // An attribute cannot be without its tag.
        let is_attribute = |foreign: &Foreign| foreign.marker.starts_with(UNIT_MARKER);
        let foreign = foreign[..inside].iter();
        let mut foreign = foreign.filter(|foreign| !is_attribute(foreign)).peekable();
        if foreign.peek().is_none() {
            return Some(content);
        }
        let copied = content.iter().filter_map(|part| match part {
            ReplacementPart::Copy(span) => Some(span.clone()),
            ReplacementPart::Text(_) => None,
        });
        let copied: Vec<_> = copied.collect();
        let in_order = copied.is_sorted_by(|a, b| a.end <= b.start);
        let copied = Spans::new(copied);
        let foreign = foreign.map(|foreign| foreign.span.clone());
        let mut lost = foreign
            .filter(|foreign| !copied.overlap(foreign))
            .peekable();
        // They can be anywhere if they have both tags of their elements, and the text of its own.
        let tags = self.tags_in(&span);
        let has_place = match (in_order, self.site.is_tied) {
            (true, true) => tags.iter().all(|tag| copied.overlap(&tag.span)),
            (true, false) => true,
            (false, true) => false,
            (false, false) => {
                lost.peek().is_none() || Unmatched::among(tags) == Unmatched::default()
            }
        };
        if !has_place {
            return None;
        }
        let mut output = Vec::with_capacity(content.len());
        for part in content {
            // Otherwise they stay between the same tags.
            if let (ReplacementPart::Copy(copy), true) = (&part, in_order) {
                while let Some(lost) = lost.next_if(|lost| lost.start < copy.start) {
                    output.push(ReplacementPart::Copy(lost));
                }
            }
            output.push(part);
        }
        output.extend(lost.map(ReplacementPart::Copy));
        Some(output)
    }

    /// The tags of the document that begin in a part of the XML.
    fn tags_in(&self, span: &Range<usize>) -> &[ElementTag<'_>] {
        let place = |at| self.tags.partition_point(|tag| tag.span.start < at);
        &self.tags[place(span.start)..place(span.end)]
    }

    fn encode(&self, text: &str, tag: Option<TagKind>, quote: Option<u8>, output: &mut String) {
        if tag == Some(TagKind::Cdata) {
            // The subfilter knows that it is in one.
            return output.push_str(text);
        }
        let in_tag = tag.is_some();
        let mut rest = 0;
        for (at, c) in text.char_indices() {
            if at < rest {
                continue;
            }
            match c {
                '&' => rest = at + self.encode_ampersand(&text[at..], in_tag, output),
                '<' => output.push_str("&lt;"),
                '>' if !in_tag => output.push_str("&gt;"),
                '"' if quote == Some(b'"') => output.push_str("&quot;"),
                '\'' if quote == Some(b'\'') => output.push_str("&apos;"),
                // An attribute would lose them otherwise.
                '\n' if self.quote.is_some() => output.push_str("&#10;"),
                '\t' if self.quote.is_some() => output.push_str("&#9;"),
                '\n' => output.push_str(self.line_break),
                '\r' if text[at + 1..].starts_with('\n') => {}
                '\r' => output.push_str("&#13;"),
                // Only a code can have it that is not from the document.
                _ if !is_xml_character(c) => {}
                _ => output.push(c),
            }
        }
    }

    /// Writes the ampersand that `text` begins with, and maybe the reference after it.
    /// Returns the length of what it wrote.
    fn encode_ampersand(&self, text: &str, in_tag: bool, output: &mut String) -> usize {
        // For the subfilter a reference was text, which it may have encoded.
        if let Some(rest) = text.strip_prefix("&amp;")
            && let Some(length) = rest.find(|c| !is_xml_name(c))
            && rest[length..].starts_with(';')
            && self.references.is_defined(&rest[..length])
        {
            output.push('&');
            output.push_str(&rest[..=length]);
            return "&amp;".len() + length + 1;
        }
        if let Some(name) = reference(text) {
            let length = name.len() + "&;".len();
            // Tags are in the document with all their references.
            let keep = self.keep_references || in_tag;
            if self.references.is_defined(name) || (keep && self.references.is_valid(name)) {
                output.push_str(&text[..length]);
                return length;
            }
            if let (true, Some(c)) = (keep, entities::character(name)) {
                output.push(c);
                return length;
            }
        }
        output.push_str("&amp;");
        1
    }
}

/// Follows a translation into CDATA sections and out of them. The document can have sections
/// that are text in the XML as well, as in `&lt;![CDATA[`.
struct Sections {
    /// Whether the text is in a section of the XML.
    in_section: bool,
    /// Whether the last section to end was one of the XML.
    is_known: bool,
}

impl Sections {
    fn new(in_section: bool) -> Self {
        Self {
            in_section,
            is_known: in_section,
        }
    }

    /// Adds text that the subfilter has written for its place. `is_section` says whether
    /// what follows it is from a section of the XML.
    fn push(
        &mut self,
        mut text: &str,
        own_tag: Option<usize>,
        is_section: bool,
        parts: &mut Vec<Part>,
    ) {
        const START: &str = SECTION_START;
        const END: &str = SECTION_END;
        let outside = Around {
            own_tag,
            ..Around::default()
        };
        let inside = Around {
            tag: Some(TagKind::Cdata),
            ..Around::default()
        };
        self.is_known |= self.in_section;
        loop {
            if self.in_section {
                let Some(end) = text.find(END) else {
                    return push(text, inside, parts);
                };
                let (section, rest) = text.split_at(end + END.len());
                push(section, inside, parts);
                text = rest;
                self.in_section = false;
                continue;
            }
            let Some(start) = text.find(START) else {
                self.is_known &= !text.contains(END);
                return push(text, outside, parts);
            };
            let (before, rest) = text.split_at(start);
            let (limit, rest) = rest.split_at(START.len());
            self.is_known &= !before.contains(END);
            push(before, outside, parts);
            self.in_section = self.is_known || (is_section && rest.is_empty());
            push(limit, if self.in_section { inside } else { outside }, parts);
            text = rest;
        }
    }
}

fn push(text: &str, around: Around, parts: &mut Vec<Part>) {
    if text.is_empty() {
        return;
    }
    match parts.last_mut() {
        // A name can be in two parts of the text.
        Some(Part::Text(last)) if last.around == around => last.text.push_str(text),
        _ => parts.push(Part::Text(NewText {
            text: text.to_owned(),
            around,
        })),
    }
}

/// What parts of the XML are called in the text of the document: markers, and tags that the
/// subfilter took for text. The document can have the same text for something else, so
/// they are told apart by their order.
struct Known {
    /// The tags among them that lack their partners.
    unmatched: Shape,
    names: Rc<Names>,
    /// By the number of their name.
    parts: HashMap<(usize, Written), VecDeque<Named>>,
    has_tags: bool,
    /// Whether new text has the mark of an attribute without its tag. Nobody would know it.
    lacks_tag: bool,
}

/// How a subfilter writes a name.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Written {
    /// As the tag that it is.
    Tag,
    /// As text in the tag that begins there.
    In(usize),
    Text,
}

/// What a name in a document stands for.
#[derive(Clone)]
enum Named {
    /// A part of the XML.
    Part(Range<usize>),
    /// Nothing.
    Text,
    /// An attribute of a tag of the XML.
    Attribute,
}

impl Known {
    /// Those in the part of the document at `span`, except for the `copied` ones.
    fn new(writer: &Writer<'_>, span: Range<usize>, copied: Vec<Range<usize>>) -> Self {
        let copied = Spans::new(copied);
        let pieces = &writer.pieces[writer.piece_at(span.start)..];
        let after = pieces.partition_point(|piece| piece.inner.start < span.end);
        let pieces = &pieces[..after];
        let is_whole = |place: &Range<usize>| {
            span.start <= place.start && place.end <= span.end && !copied.overlap(place)
        };
        let tags = pieces.chunk_by(|a, b| a.tag.is_some() && a.tag == b.tag);
        let tags = tags.filter_map(|tag| {
            let (first, last) = (tag.first()?, tag.last()?);
            let is_tag = first.tag?.kind != TagKind::Cdata;
            let place = first.inner.start..last.inner.end;
            (is_tag && is_whole(&place)).then_some((place, first.outer.start..last.outer.end))
        });
        let tags: Vec<_> = tags.collect();
        let markers = pieces.iter().filter(|piece| {
            piece.kind == PieceKind::Marker && !piece.inner.is_empty() && is_whole(&piece.inner)
        });
        let places = tags.iter().map(|(place, _)| place);
        let places = places.chain(markers.map(|piece| &piece.inner));
        let names = Names::new(places.map(|place| &writer.content[place.clone()]));
        let mut known = Self {
            unmatched: Shape::default(),
            parts: HashMap::new(),
            has_tags: !tags.is_empty(),
            lacks_tag: false,
            names: Rc::new(names),
        };
        let in_tag = writer.tag_around(span.start).is_some();
        // Where the last tag of the XML ends.
        let mut end = 0;
        let mut found = 0;
        for (name, number) in known.names.find_in(&writer.content[span.clone()]) {
            let place = span.start + name.start..span.start + name.end;
            if copied.overlap(&place) {
                continue;
            }
            let is_tag = !writer.content[place.clone()].starts_with('[');
            let piece = &pieces[pieces.partition_point(|piece| piece.inner.end <= place.start)];
            let is_marker = piece.kind == PieceKind::Marker && piece.inner == place;
            if piece.tag.is_some_and(|tag| tag.kind == TagKind::Cdata) {
                continue;
            }
            let tag = tags.binary_search_by_key(&place.start, |(tag, _)| tag.start);
            let named = match tag {
                Ok(index) if tags[index].0 == place => {
                    end = place.end;
                    found += 1;
                    let outer = tags[index].1.clone();
                    known.unmatched.add(&writer.input[outer.clone()]);
                    Named::Part(outer)
                }
                // It comes with its tag.
                _ if place.start < end && !is_marker => continue,
                _ if is_marker && piece.tag.is_some() && !in_tag => Named::Attribute,
                _ if is_marker => Named::Part(piece.outer.clone()),
                _ => Named::Text,
            };
            let written = match is_tag {
                true if writer.is_own_tag(&place) => Written::Tag,
                true => match writer.own_tag_around(place.start) {
                    Some(tag) => Written::In(tag),
                    None => Written::Text,
                },
                false => Written::Text,
            };
            let same = known.parts.entry((number, written)).or_default();
            // What was text can still be text without the tag.
            match (&named, same.back()) {
                (Named::Text, Some(Named::Attribute)) => same.push_front(named),
                _ => same.push_back(named),
            }
        }
        // With what follows it, a tag can look like another one that is longer.
        known.lacks_tag = found < tags.len() || writer.cuts_tag(&span, &copied);
        known
    }

    /// The names in new text and what each stands for. A CDATA section has none.
    fn names_in(&mut self, text: &NewText) -> Vec<(Range<usize>, Range<usize>)> {
        if self.parts.is_empty() || text.around.tag == Some(TagKind::Cdata) {
            return Vec::new();
        }
        let mut found = Vec::new();
        let mut end = 0;
        let NewText { text, around } = text;
        for (name, number) in self.names.find_in(text) {
            // It is a part of the last one.
            if name.start < end {
                continue;
            }
            // Tags that the subfilter knows are only text if it writes them with references.
            let is_as_it_is = text[name.start..].starts_with('<');
            let written = match around.own_tag {
                _ if text[name.clone()].starts_with('[') => Written::Text,
                Some(tag) => Written::In(tag),
                None if is_as_it_is && self.parts.contains_key(&(number, Written::Tag)) => {
                    Written::Tag
                }
                None => Written::Text,
            };
            let Some(same) = self.parts.get_mut(&(number, written)) else {
                continue;
            };
            // The last one stays, for a translation that repeats it.
            let first = match same.len() {
                1 => same[0].clone(),
                _ => same.pop_front().unwrap_or(Named::Text),
            };
            match first {
                Named::Part(outer) => {
                    end = name.end;
                    found.push((name, outer));
                }
                Named::Attribute => self.lacks_tag = true,
                Named::Text => {}
            }
        }
        found
    }

    /// Whether each tag that new text has the name of begins or ends an element, or lacks a
    /// partner in the old text as well. If the translation lost only one of two, the XML cannot
    /// have the other one.
    fn is_balanced(&self, input: &str, parts: &[Part]) -> bool {
        if !self.has_tags {
            return true;
        }
        let mut names = Self {
            names: Rc::clone(&self.names),
            parts: self.parts.clone(),
            unmatched: Shape::default(),
            ..*self
        };
        let mut unmatched = Shape::default();
        for part in parts {
            let Part::Text(text) = part else {
                continue;
            };
            for (name, outer) in names.names_in(text) {
                // A mark can stand for whole elements.
                if !text.text[name].starts_with('[') {
                    unmatched.add(&input[outer]);
                }
            }
        }
        unmatched == Shape::default() || unmatched == self.unmatched
    }
}

/// The names of tags without partners.
#[derive(Default, PartialEq, Eq)]
struct Shape {
    ends: Vec<String>,
    starts: Vec<String>,
}

impl Shape {
    /// Adds what follows, if that is a tag.
    fn add(&mut self, text: &str) {
        let Some(Token::Tag(tag)) = Parser::new(text).for_xml(true).next() else {
            return;
        };
        match tag.kind {
            TagKind::Start if !text.ends_with("/>") => self.starts.push(tag.name.to_owned()),
            TagKind::End if self.starts.pop_if(|name| name == tag.name).is_none() => {
                self.ends.push(tag.name.to_owned());
            }
            _ => {}
        }
    }
}

/// Ordered parts of a document that do not touch each other.
struct Spans(Vec<Range<usize>>);

impl Spans {
    fn new(mut spans: Vec<Range<usize>>) -> Self {
        spans.retain(|span| !span.is_empty());
        spans.sort_unstable_by_key(|span| span.start);
        spans.dedup_by(|next, last| {
            let touches = next.start <= last.end;
            if touches {
                last.end = last.end.max(next.end);
            }
            touches
        });
        Self(spans)
    }

    fn overlap(&self, other: &Range<usize>) -> bool {
        let first = self.0.partition_point(|span| span.end <= other.start);
        self.0.get(first).is_some_and(|span| span.start < other.end)
    }
}
