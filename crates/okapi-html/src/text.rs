//! Turns the pieces of a text unit into text with inline codes.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use okapi_core::{Code, CodeFinder, CodeKind, FOUND_CODE_TYPE, Foreign, TextFragment};

use crate::encode::is_section_limit;
use crate::parser::is_whitespace;
use crate::reference;

/// What a unit is made of, in document order. Every piece is a range of the input.
#[derive(Debug, Default)]
pub struct Draft<'a> {
    pieces: Vec<Piece>,
    codes: Vec<Code<'a>>,
    /// Attributes that are units, for a subfilter.
    marked: Vec<Foreign>,
}

/// The tags of the elements of an XML document, as far as it has been read.
#[derive(Debug, Default)]
pub struct Tags<'a> {
    /// Where each begins, and the same for the other tag of the element.
    list: Vec<(usize, Option<usize>)>,
    /// The start tag of the element around each, or around its element if it is an end tag.
    parents: Vec<Option<usize>>,
    /// The elements that have not ended, and where they are in `list`.
    open: Vec<(&'a str, usize)>,
    /// Where the tags of the root element begin.
    root: Option<(usize, Option<usize>)>,
    /// Whether another element follows that one, so that it cannot be the root.
    has_others: bool,
}

impl<'a> Tags<'a> {
    pub fn start(&mut self, name: &'a str, at: usize) {
        self.add_root(at, None);
        self.parents.push(self.parent());
        self.open.push((name, self.list.len()));
        self.list.push((at, None));
    }

    /// An element with one tag only.
    pub fn empty(&mut self, at: usize) {
        self.add_root(at, Some(at));
    }

    fn add_root(&mut self, at: usize, end: Option<usize>) {
        self.has_others |= matches!(self.root, Some((_, Some(_))));
        self.root.get_or_insert((at, end));
    }

    pub fn end(&mut self, name: &str, at: usize) {
        let start = self.open.pop_if(|(open, _)| *open == name);
        if let (Some((_, end @ None)), true) = (&mut self.root, self.open.is_empty()) {
            *end = Some(at);
        }
        let start = start.map(|(_, index)| &mut self.list[index]);
        let partner = start.map(|start| {
            start.1 = Some(at);
            start.0
        });
        self.parents.push(self.parent());
        self.list.push((at, partner));
    }

    /// The [`outer codes`](okapi_core::TextUnit::outer_codes) of a text.
    pub fn outer_codes(&self, source: &TextFragment<'_>) -> (usize, usize) {
        if self.has_others {
            return (0, 0);
        }
        let codes = &source.codes;
        let count = codes.len();
        let until = |is_before: &dyn Fn(&Range<usize>) -> bool| {
            codes.partition_point(|code| code.span.as_ref().is_some_and(is_before))
        };
        // How many codes there are up to the start of the root element, and from its end on.
        let first = self
            .root
            .map(|(start, _)| until(&|span| span.start <= start));
        let end = self.root.and_then(|(_, end)| end);
        let last = end.map_or(0, |end| count - until(&|span| span.end <= end));
        let is_after = end.is_some_and(|end| until(&|span| span.start <= end) == 0);
        let outer = match first {
            Some(first) if !is_after => (first, last),
            // All of it is before the element, or after it.
            _ => (count, count),
        };
        let is_blank = |text: &str| text.chars().all(is_whitespace);
        let before = outer.0.checked_sub(1).map_or(0, |code| codes[code].offset);
        let after = codes.get(count - outer.1);
        let after = after.map_or(source.text.len(), |code| code.offset);
        match is_blank(&source.text[..before]) && is_blank(&source.text[after..]) {
            true => outer,
            // The document is not well-formed anyway.
            false => (0, 0),
        }
    }

    /// Which of the tags began the innermost element here.
    fn parent(&self) -> Option<usize> {
        self.open.last().map(|&(_, index)| index)
    }

    /// Whether the elements that begin in `span` end there and the other way round. An empty
    /// element with one tag is not among them.
    fn are_whole(&self, span: &Range<usize>) -> bool {
        let place = |end| self.list.partition_point(|&(at, _)| at < end);
        let tags = place(span.start)..place(span.end);
        let Some(last) = tags.clone().next_back() else {
            return true;
        };
        let is_start =
            |&(at, partner): &(usize, Option<usize>)| partner.is_some_and(|partner| at < partner);
        let is_end =
            |&(at, partner): &(usize, Option<usize>)| partner.is_some_and(|partner| partner < at);
        is_start(&self.list[tags.start])
            && is_end(&self.list[last])
            && self.parents[tags.start] == self.parents[last]
    }

    /// Those in `span`, each with the place of the other tag of the element.
    fn inside(&self, span: &Range<usize>) -> impl Iterator<Item = (usize, Option<usize>)> {
        let first = self.list.partition_point(|&(at, _)| at < span.start);
        let inside = self.list[first..].iter().copied();
        inside.take_while(|&(at, _)| at < span.end)
    }
}

/// What the codes of a unit have to do with each other and with what is between them.
#[derive(Debug, Default)]
pub struct Ties {
    /// The tags in codes, each with its partner if a code has that as well.
    list: Vec<(usize, Option<usize>)>,
    /// The parts of the unit that belong to something else, in order.
    foreign: Vec<Range<usize>>,
    /// Whether that has the partner of a tag in a code.
    pub to_foreign: bool,
    /// Whether a code for a group has only a part of it.
    pub has_half: bool,
    /// How many codes begin or end a CDATA section.
    sections: usize,
}

impl Ties {
    /// Whether `codes`, the final ones of the unit, have to stay in order for a reason that
    /// they do not show.
    pub fn bind(&self, codes: &[Code<'_>]) -> bool {
        let code_at = |at: usize| {
            let after = codes.partition_point(|code| {
                let span = code.span.as_ref();
                span.is_none_or(|span| span.start <= at)
            });
            let code = after.checked_sub(1).map(|index| &codes[index]);
            code.filter(|code| code.span.as_ref().is_some_and(|span| span.contains(&at)))
        };
        // A CDATA section can have a part of an element that is not to be translated.
        let hides = |code: &&Code<'_>| code.kind == CodeKind::Placeholder || is_section_limit(code);
        let is_hidden = |&(tag, partner): &(usize, Option<usize>)| {
            let code = code_at(tag).filter(hides);
            let span = code.and_then(|code| code.span.as_ref());
            span.is_some_and(|span| partner.is_none_or(|partner| !span.contains(&partner)))
        };
        let is_alone = self.list.iter().any(|(_, partner)| partner.is_none());
        // The code finder can match only one end of a section.
        let sections = codes.iter().filter(|code| is_section_limit(code)).count();
        // So can what it matches be on both sides of something else.
        let has_foreign = |code: &Code<'_>| {
            code.span.as_ref().is_some_and(|span| {
                let next = self.foreign.partition_point(|next| next.end <= span.start);
                let next = self.foreign.get(next);
                next.is_some_and(|next| next.start < span.end)
            })
        };
        self.has_half
            || (!self.foreign.is_empty() && is_alone)
            || codes.iter().any(has_foreign)
            || self.sections != sections
            || self.list.iter().any(is_hidden)
    }
}

/// How the markers of units and groups begin.
pub const UNIT_MARKER: &str = "[#$tu";
/// The type of a code for an inline element that is not to be translated.
pub const PROTECTED_TYPE: &str = "inline excluded";
const GROUP_MARKER: &str = "[#$sg";

/// Whether a code stands for a group inside a unit.
fn is_group(code: &Code<'_>) -> bool {
    code.data.starts_with(GROUP_MARKER) && code.code_type != PROTECTED_TYPE
}

#[derive(Debug)]
enum Piece {
    Text(Range<usize>),
    Reference(Range<usize>, Option<char>),
    /// The next of the draft's codes.
    Code,
}

/// A finished unit without its surroundings.
#[derive(Debug)]
pub struct Text<'a> {
    pub source: TextFragment<'a>,
    /// Where the text is, without whitespace around it. Nothing if there is no text.
    pub span: Option<Range<usize>>,
    /// Parts of `span` that belong to something else.
    pub foreign: Vec<Range<usize>>,
}

impl<'a> Draft<'a> {
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    pub fn clear(&mut self) {
        self.pieces.clear();
        self.codes.clear();
        self.marked.clear();
    }

    /// From the first piece to the last, and what is in between but not in the text: other
    /// units, groups and attributes. The last two have markers.
    pub fn span(&mut self) -> Option<(Range<usize>, Vec<Foreign>)> {
        let mut codes = self.codes.iter();
        let mut whole: Option<Range<usize>> = None;
        let mut foreign = std::mem::take(&mut self.marked);
        for piece in &self.pieces {
            let mut group = None;
            let span = match piece {
                Piece::Text(span) | Piece::Reference(span, _) => span,
                Piece::Code => match codes.next() {
                    Some(
                        code @ Code {
                            span: Some(span), ..
                        },
                    ) => {
                        group = is_group(code).then(|| code.data.to_string());
                        span
                    }
                    _ => continue,
                },
            };
            let whole = whole.get_or_insert(span.start..span.start);
            let start = whole.end.max(span.start);
            if whole.end < start {
                foreign.push(Foreign {
                    span: whole.end..start,
                    marker: String::new(),
                });
            }
            whole.end = whole.end.max(span.end);
            if let Some(marker) = group {
                let span = start..whole.end;
                foreign.push(Foreign { span, marker });
            }
        }
        foreign.sort_by_key(|foreign| foreign.span.start);
        Some((whole?, foreign))
    }

    /// Where the tags in the unit's codes have their partners.
    pub fn ties(&self, tags: &Tags<'_>) -> Ties {
        let mut ties = Ties::default();
        let mut foreign: Vec<Range<usize>> = Vec::new();
        let mut codes = self.codes.iter();
        let mut whole: Option<Range<usize>> = None;
        for piece in &self.pieces {
            let span = match piece {
                Piece::Text(span) | Piece::Reference(span, _) => Some(span),
                Piece::Code => codes.next().and_then(|code| code.span.as_ref()),
            };
            let Some(span) = span else { continue };
            let whole = whole.get_or_insert(span.start..span.start);
            if whole.end < span.start {
                foreign.push(whole.end..span.start);
            }
            whole.end = whole.end.max(span.end);
        }
        let whole = whole.unwrap_or_default();
        for code in &self.codes {
            let Some(span) = &code.span else { continue };
            ties.sections += usize::from(is_section_limit(code));
            if is_group(code) {
                // Another element can end it, and it can take what follows its own one.
                ties.has_half |= !tags.are_whole(span);
                continue;
            }
            for (tag, partner) in tags.inside(span) {
                let partner = partner.filter(|partner| whole.contains(partner));
                let is_foreign = partner.is_some_and(|partner| {
                    let next = foreign.partition_point(|foreign| foreign.end <= partner);
                    foreign.get(next).is_some_and(|next| next.start <= partner)
                });
                ties.to_foreign |= is_foreign;
                ties.list.push((tag, partner.filter(|_| !is_foreign)));
            }
        }
        ties.foreign = foreign;
        ties
    }

    pub fn mark(&mut self, attribute: Foreign) {
        self.marked.push(attribute);
    }

    pub fn push_text(&mut self, span: Range<usize>) {
        if !span.is_empty() {
            self.pieces.push(Piece::Text(span));
        }
    }

    pub fn push_reference(&mut self, span: Range<usize>, character: Option<char>) {
        self.pieces.push(Piece::Reference(span, character));
    }

    /// Adds a code, which must have a span, and returns its index.
    pub fn push_code(&mut self, code: Code<'a>) -> usize {
        self.pieces.push(Piece::Code);
        self.codes.push(code);
        self.codes.len() - 1
    }

    /// Makes a code reach further into the input.
    pub fn extend_code(&mut self, index: usize, end: usize) {
        if let Some(span) = &mut self.codes[index].span {
            span.end = span.end.max(end);
        }
    }

    /// Makes a code reach to whatever follows it. The last code stays as it is.
    pub fn extend_code_to_next(&mut self, index: usize) {
        let is_code = |piece: &&Piece| matches!(piece, Piece::Code);
        let mut pieces = self.pieces.iter();
        if pieces.by_ref().filter(is_code).nth(index).is_none() {
            return;
        }
        let next = match pieces.next() {
            Some(Piece::Text(span) | Piece::Reference(span, _)) => Some(span.start),
            Some(Piece::Code) => self.codes[index + 1].span.as_ref().map(|span| span.start),
            None => None,
        };
        if let Some(next) = next {
            self.extend_code(index, next);
        }
    }

    /// Adds the encoded text at `span`, for example the value of an attribute.
    pub fn push_encoded(&mut self, input: &str, span: Range<usize>, in_attribute: bool) {
        let mut copied = span.start;
        let mut position = span.start;
        let text = &input[..span.end];
        while let Some(found) = memchr::memchr(b'&', &text.as_bytes()[position..]) {
            let start = position + found;
            position = start + 1;
            if let Some(reference) = reference::read(text, start, in_attribute) {
                self.push_text(copied..start);
                self.push_reference(start..reference.end, reference.character);
                copied = reference.end;
                position = copied;
            }
        }
        self.push_text(copied..span.end);
    }

    /// Whether there is a code, or text other than whitespace.
    pub fn has_content(&self, input: &str, whitespace_counts: bool) -> bool {
        let counts = |c: char| whitespace_counts || !is_java_whitespace(c);
        self.pieces.iter().any(|piece| match piece {
            Piece::Text(span) => input[span.clone()].contains(counts),
            Piece::Reference(_, character) => character.is_none_or(counts),
            Piece::Code => true,
        })
    }

    /// Finishes the unit and empties the draft.
    pub fn finish(
        &mut self,
        input: &'a str,
        preserve_whitespace: bool,
        code_finder: Option<&CodeFinder>,
    ) -> Text<'a> {
        if let ([Piece::Text(span)], None) = (self.pieces.as_slice(), code_finder)
            && let Some(text) = plain(input, span.clone(), preserve_whitespace)
        {
            self.clear();
            return text;
        }
        let mut writer = Writer {
            input,
            preserve_whitespace,
            text: String::new(),
            codes: Vec::with_capacity(self.codes.len()),
            runs: code_finder.map(|_| Vec::new()),
            space: None,
            after_return: false,
            span: None,
        };
        let mut foreign: Vec<Range<usize>> = Vec::new();
        let mut last_end = None;
        let mut codes = self.codes.drain(..);
        for piece in self.pieces.drain(..) {
            let mut code = match piece {
                Piece::Code => codes.next(),
                _ => None,
            };
            // An element that is not to be translated can begin in a group and end after
            // it. The code of the group then has its content already.
            if let (
                Some(Code {
                    span: Some(span), ..
                }),
                Some(last_end),
            ) = (&mut code, last_end)
            {
                span.start = span.start.max(last_end);
                span.end = span.end.max(last_end);
            }
            let span = match (&piece, &code) {
                (Piece::Text(span) | Piece::Reference(span, _), _) => span.clone(),
                (
                    _,
                    Some(Code {
                        span: Some(span), ..
                    }),
                ) => span.clone(),
                _ => unreachable!("codes in a draft have a span"),
            };
            if let Some(last_end) = last_end
                && last_end < span.start
            {
                foreign.push(last_end..span.start);
            }
            last_end = Some(span.end);
            match (piece, code) {
                (_, Some(code)) => writer.code(code, span),
                (Piece::Reference(_, character), _) => writer.reference(span, character),
                _ => writer.text(span),
            }
        }
        self.marked.clear();
        writer.finish(foreign, code_finder)
    }
}

/// The text at `span`, if it can be used as it is.
fn plain(input: &str, span: Range<usize>, preserve_whitespace: bool) -> Option<Text<'_>> {
    let text = &input[span.clone()];
    let (start, text) = match preserve_whitespace {
        true => (span.start, text),
        false => {
            let trimmed = text.trim_start_matches(is_whitespace);
            let start = span.end - trimmed.len();
            (start, trimmed.trim_end_matches(is_whitespace))
        }
    };
    (clean_length(text, preserve_whitespace) == text.len()).then(|| Text {
        source: TextFragment::plain(text),
        span: Some(start..start + text.len()),
        foreign: Vec::new(),
    })
}

/// How much of the start of `text` needs no change.
fn clean_length(text: &str, preserve_whitespace: bool) -> usize {
    let bytes = text.as_bytes();
    let suspicious = |(i, &byte): (usize, &u8)| match byte {
        b' ' if preserve_whitespace => false,
        // A single space between other characters stays.
        b' ' => bytes.get(i + 1).is_none_or(|&next| {
            next <= b' ' || (next == 0xE2 && starts_with_zero_width(&bytes[i + 1..]))
        }),
        b'\n' | b'\t' => !preserve_whitespace,
        0..b' ' => true,
        0xE2 => !preserve_whitespace && starts_with_zero_width(&bytes[i..]),
        // U+FFFE and U+FFFF, which XML forbids.
        0xEF => matches!(bytes[i..], [_, 0xBF, 0xBE | 0xBF, ..]),
        _ => false,
    };
    bytes
        .iter()
        .enumerate()
        .position(suspicious)
        .unwrap_or(bytes.len())
}

fn starts_with_zero_width(bytes: &[u8]) -> bool {
    bytes.starts_with("\u{200b}".as_bytes())
}

/// Text that came from the input.
#[derive(Debug)]
struct Run {
    /// In the text of the unit.
    text: Range<usize>,
    /// In the input. As long as `text` when it was copied as it is.
    input: Range<usize>,
}

struct Writer<'a> {
    input: &'a str,
    preserve_whitespace: bool,
    text: String,
    codes: Vec<Code<'a>>,
    /// Kept only if a code finder needs them.
    runs: Option<Vec<Run>>,
    /// Whitespace that becomes a space if anything follows.
    space: Option<Range<usize>>,
    after_return: bool,
    span: Option<Range<usize>>,
}

impl<'a> Writer<'a> {
    fn text(&mut self, span: Range<usize>) {
        let input = self.input;
        let mut position = span.start;
        while position < span.end {
            let rest = &input[position..span.end];
            if self.after_return && rest.starts_with('\n') {
                self.character(position..position + 1, '\n', true);
                position += 1;
                continue;
            }
            // Whitespace joins what is waiting, or is dropped at the start.
            let joins = self.space.is_some() || self.span.is_none();
            let first = rest.chars().next().unwrap_or_default();
            let clean = match !self.preserve_whitespace && joins && is_whitespace(first) {
                true => 0,
                false => clean_length(rest, self.preserve_whitespace),
            };
            if clean > 0 {
                self.push(position..position + clean, &rest[..clean]);
                position += clean;
            }
            if let Some(c) = rest[clean..].chars().next() {
                let end = position + c.len_utf8();
                self.character(position..end, c, true);
                position = end;
            }
        }
    }

    fn reference(&mut self, span: Range<usize>, character: Option<char>) {
        match character {
            Some(c) => self.character(span, c, false),
            None => self.unwritable(span.clone(), self.input[span].into()),
        }
    }

    fn character(&mut self, span: Range<usize>, c: char, raw: bool) {
        if !self.preserve_whitespace && is_whitespace(c) {
            match &mut self.space {
                Some(space) => space.end = span.end,
                None => self.space = Some(span),
            }
        } else if c == '\r' {
            self.push(span, "\n");
            self.after_return = true;
        } else if c == '\n' && self.after_return {
            // The second half of a line end.
            self.after_return = false;
            if let Some(run) = self.runs.as_mut().and_then(|runs| runs.last_mut()) {
                run.input.end = span.end;
            }
            self.reach(span);
        } else if matches!(c, '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
            && !matches!(c, '\t' | '\n')
        {
            let data = match raw {
                true => format!("&#{};", c as u32).into(),
                false => self.input[span.clone()].into(),
            };
            self.unwritable(span, data);
        } else {
            self.push(span, c.encode_utf8(&mut [0; 4]));
        }
    }

    /// XML has no way to write this character, so it becomes a code.
    fn unwritable(&mut self, span: Range<usize>, data: Cow<'a, str>) {
        let code = Code {
            span: Some(span.clone()),
            ..Code::placeholder(0, "x-control", data)
        };
        self.code(code, span);
    }

    fn code(&mut self, code: Code<'a>, span: Range<usize>) {
        self.flush_space();
        self.after_return = false;
        self.codes.push(Code {
            offset: self.text.len(),
            ..code
        });
        self.reach(span);
    }

    fn push(&mut self, span: Range<usize>, text: &str) {
        self.flush_space();
        self.after_return = false;
        self.append(span, text);
    }

    fn append(&mut self, span: Range<usize>, text: &str) {
        let start = self.text.len();
        self.text.push_str(text);
        if let Some(runs) = &mut self.runs {
            runs.push(Run {
                text: start..self.text.len(),
                input: span.clone(),
            });
        }
        self.reach(span);
    }

    fn flush_space(&mut self) {
        if let Some(space) = self.space.take()
            && self.span.is_some()
        {
            self.append(space, " ");
        }
    }

    fn reach(&mut self, span: Range<usize>) {
        match &mut self.span {
            Some(whole) => whole.end = whole.end.max(span.end),
            None => self.span = Some(span),
        }
    }

    fn finish(mut self, foreign: Vec<Range<usize>>, code_finder: Option<&CodeFinder>) -> Text<'a> {
        balance(&mut self.codes);
        if let Some(code_finder) = code_finder {
            self.protect(code_finder);
        }
        let span = self.span;
        let mut code_spans: Vec<_> = self
            .codes
            .iter()
            .filter_map(|code| code.span.clone())
            .collect();
        code_spans.sort_unstable_by_key(|span| span.start);
        let mut code_spans = code_spans.into_iter().peekable();
        // How far the codes that begin before a place reach. `foreign` is in order.
        let mut reach = 0;
        let mut in_code = |foreign: &Range<usize>| {
            while let Some(span) = code_spans.next_if(|span| span.start <= foreign.start) {
                reach = reach.max(span.end);
            }
            foreign.end <= reach
        };
        let foreign = foreign
            .into_iter()
            .filter(|foreign| {
                span.as_ref()
                    .is_some_and(|span| span.start <= foreign.start && foreign.end <= span.end)
            })
            .filter(|foreign| !in_code(foreign))
            .collect();
        Text {
            source: TextFragment {
                text: Cow::Owned(self.text),
                codes: self.codes,
            },
            span,
            foreign,
        }
    }

    /// Turns what the code finder matches into codes, together with the codes that
    /// are inside a match.
    fn protect(&mut self, code_finder: &CodeFinder) {
        // As in Okapi, a pattern sees two characters in the place of a code.
        const MARKER: &str = "\u{e103}\u{e110}";
        let mut marked = String::with_capacity(self.text.len() + self.codes.len() * MARKER.len());
        let mut copied = 0;
        let mut marks = Vec::with_capacity(self.codes.len());
        for code in &self.codes {
            marked.push_str(&self.text[copied..code.offset]);
            copied = code.offset;
            marks.push(marked.len());
            marked.push_str(MARKER);
        }
        marked.push_str(&self.text[copied..]);

        let runs = self.runs.take().unwrap_or_default();
        let old_text = std::mem::take(&mut self.text);
        let mut old_codes = std::mem::take(&mut self.codes).into_iter();
        let mut passed = 0;
        let mut copied = 0;
        let mut used = 0;
        for found in code_finder.matches(&marked) {
            // The rest of a mark that an earlier match took is gone.
            let found = found.start.max(used)..found.end;
            if found.is_empty() {
                continue;
            }
            let before = marks.partition_point(|&mark| mark + MARKER.len() <= found.start);
            for code in old_codes.by_ref().take(before - passed) {
                self.text.push_str(&old_text[copied..code.offset]);
                copied = code.offset;
                self.codes.push(Code {
                    offset: self.text.len(),
                    ..code
                });
            }
            passed = before;
            // A match can begin or end inside a mark, which then belongs to it.
            let start = match marks.get(before) {
                Some(&mark) => found.start.min(mark),
                None => found.start,
            } - before * MARKER.len();
            let mut data = String::new();
            let mut span: Option<Range<usize>> = None;
            let mut widen = |other: Range<usize>| match &mut span {
                Some(span) => {
                    span.start = span.start.min(other.start);
                    span.end = span.end.max(other.end);
                }
                None => span = Some(other),
            };
            self.text.push_str(&old_text[copied..start]);
            let mut position = start;
            while marks.get(passed).is_some_and(|&mark| mark < found.end) {
                passed += 1;
                let Some(code) = old_codes.next() else { break };
                data.push_str(&old_text[position..code.offset]);
                input_ranges(&runs, position..code.offset).for_each(&mut widen);
                data.push_str(&code.data);
                code.span.into_iter().for_each(&mut widen);
                position = code.offset;
            }
            let last_mark = passed.checked_sub(1).map(|last| marks[last] + MARKER.len());
            used = found.end.max(last_mark.unwrap_or(0));
            let end = used - passed * MARKER.len();
            data.push_str(&old_text[position..end]);
            input_ranges(&runs, position..end).for_each(&mut widen);
            copied = end;
            self.codes.push(Code {
                span,
                ..Code::placeholder(self.text.len(), FOUND_CODE_TYPE, data)
            });
        }
        for code in old_codes {
            self.text.push_str(&old_text[copied..code.offset]);
            copied = code.offset;
            self.codes.push(Code {
                offset: self.text.len(),
                ..code
            });
        }
        self.text.push_str(&old_text[copied..]);
        balance(&mut self.codes);
    }
}

/// Where a part of a unit's text came from.
fn input_ranges(runs: &[Run], text: Range<usize>) -> impl Iterator<Item = Range<usize>> {
    let first = runs.partition_point(|run| run.text.end <= text.start);
    runs[first..]
        .iter()
        .take_while(move |run| run.text.start < text.end)
        .map(move |run| {
            if run.text.len() != run.input.len() {
                return run.input.clone();
            }
            let start = run.text.start.max(text.start) - run.text.start;
            let end = run.text.end.min(text.end) - run.text.start;
            run.input.start + start..run.input.start + end
        })
}

/// Finds the partner of each code and numbers the codes from 1.
fn balance(codes: &mut [Code<'_>]) {
    if !pair_nested(codes) {
        pair_overlapping(codes);
    }
}

/// Pairs codes in which everything is closed in order.
fn pair_nested(codes: &mut [Code<'_>]) -> bool {
    let mut open: Vec<usize> = Vec::new();
    for i in 0..codes.len() {
        match codes[i].kind {
            CodeKind::Open => open.push(i),
            CodeKind::Close => match open.pop() {
                Some(partner) if codes[partner].code_type == codes[i].code_type => {}
                _ => return false,
            },
            CodeKind::Placeholder => {}
        }
    }
    if !open.is_empty() {
        return false;
    }
    let mut next = 1;
    for code in codes {
        match code.kind {
            CodeKind::Close => code.id = open.pop().unwrap_or_default() as u32,
            _ => {
                code.id = next;
                next += 1;
            }
        }
        if code.kind == CodeKind::Open {
            open.push(code.id as usize);
        }
        code.paired = code.kind != CodeKind::Placeholder;
    }
    true
}

/// Pairs codes that overlap or lack a partner, by the same steps as Okapi's
/// `TextFragment.balanceMarkers`, which Okapi runs twice.
fn pair_overlapping(codes: &mut [Code<'_>]) {
    let mut last_id = 0;
    let mut ids: Vec<Option<u32>> = codes
        .iter()
        .map(|code| {
            (code.kind != CodeKind::Close).then(|| {
                last_id += 1;
                last_id
            })
        })
        .collect();
    let mut partners = vec![None; codes.len()];
    for _ in 0..2 {
        pair_once(codes, &mut ids, &mut partners, &mut last_id);
    }
    // Codes that share a number go on sharing one.
    let mut numbers = HashMap::new();
    let mut next = 1;
    for (code, id) in codes.iter_mut().zip(ids) {
        let shared = numbers.get(&id).copied();
        code.id = match (code.kind, shared) {
            (CodeKind::Close, Some(number)) => number,
            _ => {
                next += 1;
                next - 1
            }
        };
        if code.kind == CodeKind::Open {
            numbers.insert(id, code.id);
        }
    }
}

fn pair_once(
    codes: &mut [Code<'_>],
    ids: &mut [Option<u32>],
    partners: &mut [Option<usize>],
    last_id: &mut u32,
) {
    let mut had_id: Vec<bool> = ids.iter().map(Option::is_some).collect();
    let mut taken = vec![false; codes.len()];
    let mut candidates = Candidates::new(codes);
    for i in 0..codes.len() {
        match codes[i].kind {
            CodeKind::Placeholder => codes[i].paired = false,
            CodeKind::Close => {
                codes[i].paired = taken[i];
                if !taken[i] && !had_id[i] {
                    *last_id += 1;
                    ids[i] = Some(*last_id);
                }
            }
            CodeKind::Open => {
                let earlier = partners[i].filter(|&j| ids[j] == ids[i] && !taken[j]);
                let (partner, paired) = match (earlier, candidates.partner(i)) {
                    (Some(partner), _) => (partner, true),
                    (None, Partner::Nested(partner)) => (partner, true),
                    (None, Partner::Overlapping(partner)) => (partner, false),
                    (None, Partner::None) => {
                        codes[i].paired = false;
                        continue;
                    }
                };
                ids[partner] = ids[i];
                partners[i] = Some(partner);
                codes[i].paired = paired;
                if paired {
                    taken[partner] = true;
                    candidates.take(partner);
                } else {
                    had_id[partner] = true;
                }
            }
        }
    }
}

enum Partner {
    Nested(usize),
    Overlapping(usize),
    None,
}

/// Where the partners of the opening codes can be.
struct Candidates {
    /// For each opening or closing code, the closing codes at its level that are not
    /// taken. The level counts open elements of the same type.
    free: Vec<BTreeSet<usize>>,
    level: Vec<usize>,
    /// The closing code that comes after equally many opening and closing ones.
    nested: Vec<Option<usize>>,
}

impl Candidates {
    fn new(codes: &[Code<'_>]) -> Self {
        let mut free: Vec<BTreeSet<usize>> = Vec::new();
        let mut levels: HashMap<(&str, i32), usize> = HashMap::new();
        let mut depths: HashMap<&str, i32> = HashMap::new();
        let mut level = vec![0; codes.len()];
        let mut nested = vec![None; codes.len()];
        let mut open = Vec::new();
        for (i, code) in codes.iter().enumerate() {
            if code.kind == CodeKind::Placeholder {
                continue;
            }
            let depth = depths.entry(&code.code_type).or_default();
            let outside = match code.kind {
                CodeKind::Open => *depth,
                _ => *depth - 1,
            };
            level[i] = *levels.entry((&code.code_type, outside)).or_insert_with(|| {
                free.push(BTreeSet::new());
                free.len() - 1
            });
            if code.kind == CodeKind::Open {
                *depth += 1;
                open.push(i);
            } else {
                *depth -= 1;
                free[level[i]].insert(i);
                if let Some(partner) = open.pop() {
                    nested[partner] = Some(i);
                }
            }
        }
        Self {
            free,
            level,
            nested,
        }
    }

    fn take(&mut self, close: usize) {
        self.free[self.level[close]].remove(&close);
    }

    /// The closing code in the right place, else the first one after that place,
    /// else the last one before it.
    fn partner(&self, open: usize) -> Partner {
        let free = &self.free[self.level[open]];
        let nested = self.nested[open];
        if let Some(nested) = nested {
            if free.contains(&nested) {
                return Partner::Nested(nested);
            }
            if let Some(&after) = free.range(nested..).next() {
                return Partner::Overlapping(after);
            }
        }
        let before = free.range(open..nested.unwrap_or(usize::MAX)).next_back();
        before.map_or(Partner::None, |&before| Partner::Overlapping(before))
    }
}

/// Java's `Character.isWhitespace`, which leaves out no-break spaces.
fn is_java_whitespace(c: char) -> bool {
    match c {
        '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}' => false,
        '\u{1c}'..='\u{1f}' => true,
        _ => c.is_whitespace(),
    }
}
