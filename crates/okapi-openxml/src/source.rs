//! Where the pieces of a paragraph are in the XML, so that a merge can write them again.

use std::ops::Range;

use crate::codes::Unprotected;
use crate::properties::Fonts;
use crate::tokens::{Kind, Tokens};

/// Tokens in the order in which they are written. Only a merge notes them, so they take
/// little space where there are none.
#[derive(Debug, Clone, Default)]
#[allow(clippy::box_collection)]
pub(crate) struct Source(Option<Box<Vec<Range<usize>>>>);

impl Source {
    pub fn add(&mut self, tokens: Range<usize>) {
        if tokens.is_empty() {
            return;
        }
        let list = self.0.get_or_insert_default();
        match list.last_mut() {
            Some(last) if last.end == tokens.start => last.end = tokens.end,
            _ => list.push(tokens),
        }
    }

    pub fn append(&mut self, other: Self) {
        match self.is_empty() {
            true => *self = other,
            false => other.ranges().for_each(|tokens| self.add(tokens)),
        }
    }

    /// Adds tokens before those that come later in the part, if they are not there.
    pub fn insert(&mut self, tokens: Range<usize>) {
        let list = self.0.get_or_insert_default();
        let place = list.partition_point(|range| range.start < tokens.start);
        let is_there = place
            .checked_sub(1)
            .is_some_and(|before| list[before].end >= tokens.end);
        if !is_there {
            list.insert(place, tokens);
        }
    }

    /// Takes away all that comes after `token`, or nothing if that is not there.
    pub fn split_after(&mut self, token: usize) -> Self {
        let mut rest = Self::default();
        let Some(list) = &mut self.0 else {
            return rest;
        };
        if let Some(place) = list.iter().position(|range| range.contains(&token)) {
            rest.add(token + 1..list[place].end);
            list[place].end = token + 1;
            list.drain(place + 1..).for_each(|range| rest.add(range));
        }
        rest
    }

    /// Takes away the end of the paragraph, if that is the last token.
    pub fn split_last(&mut self, tokens: &Tokens<'_>) -> Self {
        let mut end = Self::default();
        let Some(list) = &mut self.0 else {
            return end;
        };
        if let Some(last) = list.pop_if(|last| tokens.ends(last.end - 1, "p")) {
            end.add(last.end - 1..last.end);
            if last.len() > 1 {
                list.push(last.start..last.end - 1);
            }
        }
        if list.is_empty() {
            self.0 = None;
        }
        end
    }

    /// Whether there is anything but the ends of a paragraph and marks that nobody sees.
    pub fn is_visible(&self, tokens: &Tokens<'_>) -> bool {
        self.ranges().flatten().any(|token| {
            let local = tokens.local(token);
            let is_mark = local.ends_with("Start") || local.ends_with("End");
            tokens.kind(token) == Kind::Start && !is_mark && local != "proofErr"
        })
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    pub fn ranges(&self) -> impl Iterator<Item = Range<usize>> {
        self.0.iter().flat_map(|list| list.iter().cloned())
    }
}

/// The run that shows how text with some formatting is written.
#[derive(Debug, Clone)]
pub(crate) struct Origin {
    /// The token that starts the run.
    pub run: usize,
    /// The start of its formatting, if it has any.
    pub format: Option<usize>,
    /// The fonts, if those of other runs were added.
    pub fonts: Option<Fonts>,
}

/// How to write a paragraph whose text has changed.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    /// The tokens that the paragraph takes the place of.
    pub region: Range<usize>,
    /// What comes before the text, beginning with the start of the paragraph.
    pub start: Source,
    /// What each code of the text unit stands for.
    pub codes: Vec<CodeSource>,
    /// What comes after the text, up to the end of the paragraph.
    pub end: Source,
    /// The run of the next paragraph that is part of this one.
    pub claimed: Option<Range<usize>>,
    /// The run in it that is part of the paragraph before it.
    pub missing: Option<Range<usize>>,
    /// Whether something visible that has no code is not where it was.
    pub is_displaced: bool,
    /// The formatting of text that is in no code.
    pub base: Option<Box<Origin>>,
    /// The text with the codes above, if some of it became codes of the unit.
    pub unprotected: Option<Box<Unprotected>>,
}

impl Plan {
    /// All that the paragraph is written from.
    pub fn region_with_claimed(&self) -> Range<usize> {
        let end = self.claimed.as_ref().map_or(0, |run| run.end);
        self.region.start..self.region.end.max(end)
    }

    /// The first token of each piece that is written from the text of the unit, and not from
    /// tokens.
    pub fn texts(&self) -> Vec<usize> {
        let codes = self.codes.iter();
        let sources = codes.flat_map(|code| [&code.silent, &code.source]);
        let sources = sources.chain([&self.start, &self.end]);
        let mut kept: Vec<_> = sources.flat_map(Source::ranges).collect();
        kept.sort_unstable_by_key(|range| range.start);
        let mut texts = Vec::new();
        let mut next = self.region.start;
        for range in kept {
            if range.start > next {
                texts.push(next);
            }
            next = next.max(range.end);
        }
        if next < self.region.end {
            texts.push(next);
        }
        texts
    }
}

#[derive(Debug)]
pub(crate) struct CodeSource {
    pub role: Role,
    /// What comes before it but does not belong to it.
    pub silent: Source,
    pub source: Source,
}

#[derive(Debug, Clone)]
pub(crate) enum Role {
    /// The start and end of text with other formatting.
    OpenFormat(Option<Box<Origin>>),
    CloseFormat,
    /// The start and end of an element with runs inside, such as a link.
    OpenContainer(Option<Box<Origin>>),
    CloseContainer,
    /// Part of a run.
    InRun,
    /// Something between runs, or whole runs.
    Between,
}
