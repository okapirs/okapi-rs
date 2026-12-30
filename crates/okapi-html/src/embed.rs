//! Documents inside an XML document: what a subfilter gets to read, and how its changes
//! go back into the XML.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use okapi_core::{Foreign, Place, Replacement, ReplacementPart, Site};

use crate::config::Config;
use crate::encode::{References, line_break, reference, split_section_ends};
use crate::parser::{Parser, TagKind, Token};
use crate::text::UNIT_MARKER;
use crate::{entities, tag};

/// A part of a document and where it is written in the XML around it.
#[derive(Debug, PartialEq, Eq)]
struct Piece<'a> {
    text: Cow<'a, str>,
    /// Where `text` is in the document.
    inner: Range<usize>,
    /// Where it is in the XML.
    outer: Range<usize>,
    /// Where the tag begins that it is a part of.
    tag: Option<usize>,
    kind: PieceKind,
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
        tag: Option<usize>,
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

    fn marker(&mut self, foreign: &'a Foreign, tag: Option<usize>) {
        let marker = (&*foreign.marker).into();
        self.push(PieceKind::Marker, marker, foreign.span.clone(), tag);
    }

    fn copy(&mut self, span: Range<usize>, tag: Option<usize>) {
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
    for token in Parser::new(&source[span.clone()]) {
        match token {
            Token::Text(part) => pieces.lines(place(part)),
            Token::Reference(part, Some(c)) if !config.preserve_references => {
                let c = if c == '\r' { '\n' } else { c };
                pieces.character(c, place(part));
            }
            Token::Reference(part, _) => pieces.copy(place(part), None),
            Token::Tag(tag) => {
                let Range { mut start, end } = place(tag.span());
                let tag = Some(start);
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
    edits: &[Replacement],
) -> Vec<Replacement> {
    let span = site.span.clone();
    let pieces = match site.place {
        Place::Verbatim => {
            // Seen as a whole, as an end of the section can come from two edits.
            let text = apply(content, 0..content.len(), edits);
            return vec![whole(span, split_section_ends(&text).into_owned())];
        }
        Place::Content => text_pieces(config, input, site),
        Place::Quoted | Place::Unquoted => attribute_pieces(input, span.clone()),
    };
    let writer = Writer {
        content,
        site,
        pieces,
        references: References::of(&input[span.clone()]),
        keep_references: config.preserve_references && site.place == Place::Content,
        line_break: line_break(input),
        quote: match site.place {
            Place::Quoted => Some(input.as_bytes()[span.start - 1]),
            Place::Unquoted => Some(b'"'),
            Place::Content | Place::Verbatim => None,
        },
    };
    let changes = edits.iter().map(|edit| writer.replacement(edit)).collect();
    if site.place != Place::Unquoted {
        return changes;
    }
    // Nothing between the quotes can be one, which it could without them.
    let value = apply(input, span.clone(), &changes).replace('"', "&quot;");
    vec![whole(span, format!("\"{value}\""))]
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
    content: &'a str,
    site: &'a Site,
    pieces: Vec<Piece<'a>>,
    references: References<'a>,
    /// Whether the document has references as they are in the XML.
    keep_references: bool,
    line_break: &'static str,
    /// The quote around the document.
    quote: Option<u8>,
}

/// New text of the document, and whether it is inside a tag of the XML.
struct NewText {
    text: String,
    in_tag: bool,
}

enum Part {
    Text(NewText),
    /// A part of the XML.
    Copy(Range<usize>),
}

impl Writer<'_> {
    fn replacement(&self, edit: &Replacement) -> Replacement {
        let mut parts = Vec::new();
        let start = match self.pieces.get(self.piece_at(edit.span.start)) {
            Some(piece) if piece.is_verbatim() => {
                piece.outer.start + (edit.span.start - piece.inner.start)
            }
            // The part of it that is before the edit has to be written again.
            Some(piece) if !edit.span.is_empty() => {
                self.push_text(piece.inner.start..edit.span.start, &mut parts);
                piece.outer.start
            }
            Some(piece) => piece.outer.start,
            None => self.site.span.end,
        };
        let mut copied = Vec::new();
        let mut at = edit.span.start;
        for part in &edit.content {
            match part {
                ReplacementPart::Text(text) => push(text, self.is_in_tag(at), &mut parts),
                ReplacementPart::Copy(span) => {
                    self.copy(span.clone(), &mut parts);
                    copied.push(span.clone());
                    at = span.end;
                }
            }
        }
        let end = match edit.span.is_empty() {
            true => start,
            false => match &self.pieces[self.piece_at(edit.span.end - 1)] {
                piece if piece.is_verbatim() => {
                    piece.outer.start + (edit.span.end - piece.inner.start)
                }
                piece => {
                    self.push_text(edit.span.end..piece.inner.end, &mut parts);
                    piece.outer.end
                }
            },
        };
        let mut known = Known::new(self, edit.span.clone(), copied);
        if !known.is_balanced(&parts) {
            known.tags_are_text = true;
        }
        let mut content = Vec::new();
        for part in parts {
            match part {
                Part::Text(text) => self.write(&text, &mut known, &mut content),
                Part::Copy(span) => content.push(ReplacementPart::Copy(span)),
            }
        }
        self.add_lost(start..end, &mut content);
        Replacement {
            span: start..end,
            content,
        }
    }

    /// The piece with the character at `at`.
    fn piece_at(&self, at: usize) -> usize {
        self.pieces.partition_point(|piece| piece.inner.end <= at)
    }

    /// Whether what is before and after a place are parts of the same tag.
    fn is_in_tag(&self, at: usize) -> bool {
        let tag_at = |at| self.pieces.get(self.piece_at(at))?.tag;
        at > 0 && tag_at(at).is_some_and(|tag| tag_at(at - 1) == Some(tag))
    }

    /// Text of the document that the XML cannot be copied for.
    fn push_text(&self, span: Range<usize>, parts: &mut Vec<Part>) {
        let in_tag = self.is_in_tag(span.start) || self.is_in_tag(span.end);
        push(&self.content[span], in_tag, parts);
    }

    /// Adds where a part of the document is in the XML. A piece that is not written as it is
    /// can only be copied as a whole.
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
            let first = &self.pieces[self.piece_at(start)];
            let last = &self.pieces[self.piece_at(end - 1)];
            let start = first.outer.start + (start - first.inner.start);
            let end = last.outer.end - (last.inner.end - end);
            parts.push(Part::Copy(start..end));
        }
        self.push_text(rest, parts);
    }

    /// Writes text with the parts of the XML that it names.
    fn write(&self, text: &NewText, known: &mut Known, output: &mut Vec<ReplacementPart>) {
        let NewText { text, in_tag } = text;
        let mut copied = 0;
        let mut encoded = String::with_capacity(text.len());
        for (name, span) in known.names_in(text) {
            if name.start < copied {
                continue;
            }
            self.encode(&text[copied..name.start], *in_tag, &mut encoded);
            output.push(ReplacementPart::Text(std::mem::take(&mut encoded)));
            output.push(ReplacementPart::Copy(span));
            copied = name.end;
        }
        self.encode(&text[copied..], *in_tag, &mut encoded);
        output.push(ReplacementPart::Text(encoded));
    }

    /// Adds the parts of the XML inside `span` that do not belong to the document and that
    /// `content` does not have.
    fn add_lost(&self, span: Range<usize>, content: &mut Vec<ReplacementPart>) {
        let foreign = &self.site.foreign;
        let first = foreign.partition_point(|foreign| foreign.span.start < span.start);
        let foreign = &foreign[first..];
        let inside = foreign.partition_point(|foreign| foreign.span.end <= span.end);
        // An attribute cannot be without its tag.
        let foreign = foreign[..inside]
            .iter()
            .filter(|foreign| !foreign.marker.starts_with(UNIT_MARKER));
        let mut foreign = foreign.peekable();
        if foreign.peek().is_none() {
            return;
        }
        let copied = content.iter().filter_map(|part| match part {
            ReplacementPart::Copy(span) => Some(span.clone()),
            ReplacementPart::Text(_) => None,
        });
        let copied: Vec<_> = copied.collect();
        // They stay between the same tags, unless the translation moved some.
        let in_order = copied.is_sorted_by(|a, b| a.end <= b.start);
        let copied = Spans::new(copied);
        let mut lost = foreign
            .filter(|foreign| !copied.overlap(&foreign.span))
            .map(|foreign| ReplacementPart::Copy(foreign.span.clone()))
            .peekable();
        if in_order {
            for part in std::mem::take(content) {
                if let ReplacementPart::Copy(next) = &part {
                    while let Some(lost) = lost.next_if(|lost| {
                        matches!(lost, ReplacementPart::Copy(lost) if lost.start < next.start)
                    }) {
                        content.push(lost);
                    }
                }
                content.push(part);
            }
        }
        content.extend(lost);
    }

    fn encode(&self, text: &str, in_tag: bool, output: &mut String) {
        let mut rest = 0;
        for (at, c) in text.char_indices() {
            if at < rest {
                continue;
            }
            match c {
                '&' => rest = at + self.encode_ampersand(&text[at..], in_tag, output),
                '<' => output.push_str("&lt;"),
                '>' if !in_tag => output.push_str("&gt;"),
                '"' if self.quote == Some(b'"') => output.push_str("&quot;"),
                '\'' if self.quote == Some(b'\'') => output.push_str("&apos;"),
                // An attribute would lose them otherwise.
                '\n' if self.quote.is_some() => output.push_str("&#10;"),
                '\t' if self.quote.is_some() => output.push_str("&#9;"),
                '\n' => output.push_str(self.line_break),
                '\r' if text[at + 1..].starts_with('\n') => {}
                '\r' => output.push_str("&#13;"),
                _ => output.push(c),
            }
        }
    }

    /// Writes the ampersand that `text` begins with, and maybe the reference after it.
    /// Returns the length of what it wrote.
    fn encode_ampersand(&self, text: &str, in_tag: bool, output: &mut String) -> usize {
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
            // For the subfilter such a reference was text, which it may have encoded.
            if let Some(rest) = text.strip_prefix("&amp;")
                && let Some(length) = rest.find(';')
                && self.references.is_defined(&rest[..length])
            {
                output.push('&');
                output.push_str(&rest[..=length]);
                return "&amp;".len() + length + 1;
            }
        }
        output.push_str("&amp;");
        1
    }
}

fn push(text: &str, in_tag: bool, parts: &mut Vec<Part>) {
    if text.is_empty() {
        return;
    }
    match parts.last_mut() {
        // A name can be in two parts of the text.
        Some(Part::Text(last)) if last.in_tag == in_tag => last.text.push_str(text),
        _ => parts.push(Part::Text(NewText {
            text: text.to_owned(),
            in_tag,
        })),
    }
}

/// What parts of the XML are called in the text of the document: markers, and tags that the
/// subfilter took for text. The document can have the same text for something else, so
/// they are told apart by their order.
struct Known {
    names: HashMap<String, VecDeque<Option<Range<usize>>>>,
    has_tags: bool,
    tags_are_text: bool,
}

impl Known {
    /// Those in the part of the document at `span`, except for the `copied` ones.
    fn new(writer: &Writer<'_>, span: Range<usize>, copied: Vec<Range<usize>>) -> Self {
        let mut known = Self {
            names: HashMap::new(),
            has_tags: false,
            tags_are_text: false,
        };
        let copied = Spans::new(copied);
        let pieces = &writer.pieces[writer.piece_at(span.start)..];
        let after = pieces.partition_point(|piece| piece.inner.start < span.end);
        let pieces = &pieces[..after];
        let mut has_markers = false;
        for piece in pieces.iter().filter(|piece| !copied.overlap(&piece.inner)) {
            known.has_tags |= piece.tag.is_some();
            has_markers |= piece.kind == PieceKind::Marker;
        }
        if !known.has_tags && !has_markers {
            return known;
        }
        let text = &writer.content[span.clone()];
        for name in names(text, known.has_tags) {
            let place = span.start + name.start..span.start + name.end;
            if copied.overlap(&place) {
                continue;
            }
            let first = pieces.partition_point(|piece| piece.inner.end <= place.start);
            let piece = &pieces[first];
            let is_tag = text[name.clone()].starts_with('<');
            let outer = match piece.tag {
                Some(tag) if is_tag && tag == piece.outer.start => {
                    let after = pieces.partition_point(|piece| piece.inner.start < place.end);
                    let last = &pieces[after - 1];
                    (last.inner.end == place.end).then(|| tag..last.outer.end)
                }
                _ if piece.kind == PieceKind::Marker && piece.inner == place => {
                    Some(piece.outer.clone())
                }
                _ => None,
            };
            let same = known.names.entry(text[name].to_owned()).or_default();
            same.push_back(outer);
        }
        known
    }

    /// The names in new text and what each stands for.
    fn names_in(&mut self, text: &str) -> Vec<(Range<usize>, Range<usize>)> {
        if self.names.is_empty() {
            return Vec::new();
        }
        let mut found = Vec::new();
        for name in names(text, self.has_tags) {
            if self.tags_are_text && text[name.clone()].starts_with('<') {
                continue;
            }
            if let Some(same) = self.names.get_mut(&text[name.clone()]) {
                // The last one stays, for a translation that repeats it.
                let first = match same.len() {
                    1 => same[0].clone(),
                    _ => same.pop_front().flatten(),
                };
                found.extend(first.map(|outer| (name, outer)));
            }
        }
        found
    }

    /// Whether each tag that new text has the name of begins or ends an element. If the
    /// translation lost only one of two, the other one cannot be a tag either.
    fn is_balanced(&self, parts: &[Part]) -> bool {
        if !self.has_tags {
            return true;
        }
        let mut names = Self {
            names: self.names.clone(),
            ..*self
        };
        let mut open = Vec::new();
        for part in parts {
            let Part::Text(NewText { text, .. }) = part else {
                continue;
            };
            for (name, _) in names.names_in(text) {
                let Some(Token::Tag(tag)) = Parser::new(&text[name.clone()]).next() else {
                    continue;
                };
                match tag.kind {
                    TagKind::Start if text[name].ends_with("/>") => {}
                    TagKind::Start => open.push(tag.name),
                    TagKind::End if open.pop() != Some(tag.name) => return false,
                    _ => {}
                }
            }
        }
        open.is_empty()
    }
}

/// Where `text` has what could be a name, in order.
fn names(text: &str, with_tags: bool) -> Vec<Range<usize>> {
    let markers = text.match_indices("[#$").filter_map(|(start, _)| {
        let name = &text[start + 3..];
        let length = name.find(|c: char| !c.is_ascii_alphanumeric() && c != '_')?;
        let end = start + 3 + length;
        text[end..].starts_with(']').then_some(start..end + 1)
    });
    let mut names: Vec<_> = markers.collect();
    if with_tags {
        names.extend(Parser::new(text).filter_map(|token| match token {
            Token::Tag(tag) => Some(tag.span()),
            _ => None,
        }));
        names.sort_unstable_by_key(|name| name.start);
    }
    names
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
