//! Writes the translations into the parts of a document.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use okapi_core::{
    Code, CodeKind, Edits, IssueKind, MergeIssue, MergeReport, Output, Part, TextFragment,
    TextUnit, Translations,
};
use quick_xml::escape::escape;

use crate::codes::CodePart;
use crate::config::WordConfig;
use crate::links::address;
use crate::locale::{Changes, Locale};
use crate::slide_styles::ShapeOptions;
use crate::source::{CodeSource, Origin, Plan, Role, Source};
use crate::strings::is_text_itself;
use crate::symbols::{Namespace, Symbols};
use crate::tokens::{Kind, Tokens, children};
use crate::units::{PlacedUnit, UnitPlace};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

/// The changes to one part.
pub(crate) struct PartMerge<'m> {
    /// The path of the part.
    name: &'m str,
    /// The XML of the part.
    pub text: &'m str,
    pub translations: &'m Translations,
    pub report: &'m mut MergeReport,
    pub edits: Edits,
    locale: Option<&'m Locale>,
    alternatives: Option<Alternatives>,
    /// The starts of runs that went to the paragraph before the one they were in.
    moved: HashSet<usize>,
    config: &'m WordConfig,
}

/// What replaces a paragraph or the value of an attribute.
struct Change {
    span: Range<usize>,
    /// A run after the paragraph that it takes with it.
    moved: Option<Range<usize>>,
    items: Vec<Item>,
    /// Whether it can be in the document a second time, for older programs. Names of
    /// pictures are not.
    is_copied: bool,
    /// How many other units it is inside of.
    depth: usize,
}

impl<'m> PartMerge<'m> {
    pub fn new(
        (name, text): (&'m str, &'m str),
        translations: &'m Translations,
        locale: Option<&'m Locale>,
        config: &'m WordConfig,
        report: &'m mut MergeReport,
    ) -> Self {
        Self {
            name,
            text,
            config,
            translations,
            report,
            edits: Edits::new(text),
            locale,
            alternatives: None,
            moved: HashSet::new(),
        }
    }

    /// Changes what does not belong to a unit. That has to come first. `shapes` are those of a
    /// slide.
    pub fn start(&mut self, tokens: &Tokens<'_>, shapes: Option<ShapeOptions<'_>>) -> Result<()> {
        match self.locale {
            Some(locale) => locale.change_part(tokens, shapes, &mut self.edits),
            None => Ok(()),
        }
    }

    /// Writes a unit and those nested in it.
    pub fn units(
        &mut self,
        tokens: &Tokens<'_>,
        symbols: &Symbols,
        units: &mut [PlacedUnit<'_>],
    ) -> Result<()> {
        let outer = units.first().and_then(|unit| match &unit.place {
            UnitPlace::Paragraph(plan) | UnitPlace::Scattered(plan) => {
                Some(tokens.bytes(&plan.region_with_claimed()))
            }
            UnitPlace::Attribute { .. } | UnitPlace::Escaped(_) | UnitPlace::Plain(_) => None,
        });
        let mut changes = Vec::new();
        for placed in units.iter_mut() {
            let PlacedUnit { unit, place, depth } = placed;
            let depth = *depth;
            let translations = self.translations;
            let target = translations.target_in(self.name, unit, self.report);
            match place {
                UnitPlace::Scattered(_) if target.is_some() => {
                    self.report_issue(unit, IssueKind::NotWritten);
                }
                UnitPlace::Scattered(_) => {}
                UnitPlace::Attribute { span, is_name } => {
                    if let Some((target, _)) = target {
                        self.report_lost(unit, &target);
                        let Some(text) = self.with_codes(unit, &target) else {
                            self.report_issue(unit, IssueKind::NotWritten);
                            continue;
                        };
                        let text = Item::Text(escape_attribute(&text));
                        changes.push(Change {
                            span: span.clone(),
                            moved: None,
                            items: vec![text],
                            is_copied: !*is_name,
                            depth,
                        });
                    }
                }
                UnitPlace::Escaped(span) => {
                    if let Some((target, _)) = target {
                        self.report_lost(unit, &target);
                        let text = Item::Text(escape_attribute(&address(&target.text)));
                        changes.push(Change {
                            span: span.clone(),
                            moved: None,
                            items: vec![text],
                            is_copied: false,
                            depth,
                        });
                    }
                }
                UnitPlace::Plain(start) => {
                    if let Some((target, _)) = target {
                        self.report_lost(unit, &target);
                        let start = *start;
                        let Some(text) = self.with_codes(unit, &target) else {
                            self.report_issue(unit, IssueKind::NotWritten);
                            continue;
                        };
                        changes.push(Change {
                            span: tokens.bytes(&(start..tokens.partner(start) + 1)),
                            moved: None,
                            items: plain(tokens, start, &text),
                            is_copied: false,
                            depth,
                        });
                    }
                }
                UnitPlace::Paragraph(plan) => {
                    // The paragraph before it has this run only if it was written again.
                    let missing = plan.missing.take();
                    if let Some(run) = missing.filter(|run| !self.moved.contains(&run.start)) {
                        plan.start.insert(run);
                    }
                    let written = match &target {
                        Some((target, _)) => self.write(tokens, symbols, plan, unit, target)?,
                        None => None,
                    };
                    let span = tokens.bytes(&plan.region);
                    match written {
                        Some(written) => {
                            if written.is_misplaced {
                                self.report_issue(unit, IssueKind::MisplacedCodes);
                            }
                            let moved = plan.claimed.as_ref().map(|claimed| {
                                self.moved.insert(claimed.start);
                                tokens.bytes(claimed)
                            });
                            changes.push(Change {
                                span,
                                moved,
                                items: written.items,
                                is_copied: true,
                                depth,
                            });
                        }
                        None => {
                            if target.is_some() {
                                self.report_issue(unit, IssueKind::NotWritten);
                            }
                        }
                    }
                }
            }
        }
        // The outer ones copy what they contain, so the inner ones have to come first. Others
        // stay in order, as a paragraph can take a run from the next one.
        changes.sort_by_key(|change| Reverse(change.depth));
        let mut texts = None;
        for change in changes {
            let (span, moved) = (change.span.clone(), change.moved);
            self.edits
                .replace_with(tokens.text(), span, moved, true, |output| {
                    for item in &change.items {
                        item.push(tokens, output);
                    }
                });
            if let Some(outer) = outer.as_ref().filter(|outer| **outer != change.span)
                && change.is_copied
            {
                let texts = texts.get_or_insert_with(|| texts_of(tokens, units));
                self.remove_fallbacks(tokens, change.span.start, outer, texts);
            }
        }
        Ok(())
    }

    /// A string of a worksheet with a translation, or nothing if there is no way to write it.
    pub fn string(
        &mut self,
        tokens: &Tokens<'_>,
        symbols: &Symbols,
        placed: &PlacedUnit<'_>,
        target: &TextFragment<'_>,
    ) -> Result<Option<String>> {
        let unit = &placed.unit;
        let items = match &placed.place {
            UnitPlace::Plain(start) => {
                self.report_lost(unit, target);
                let text = self.with_codes(unit, target);
                text.map(|text| plain(tokens, *start, &text))
            }
            UnitPlace::Paragraph(plan) => {
                let written = self.write(tokens, symbols, plan, unit, target)?;
                if written.as_ref().is_some_and(|written| written.is_misplaced) {
                    self.report_issue(unit, IssueKind::MisplacedCodes);
                }
                written.map(|written| written.items)
            }
            _ => None,
        };
        if items.is_none() {
            self.report_issue(unit, IssueKind::NotWritten);
        }
        Ok(items.map(|items| {
            let mut text = String::new();
            for item in items {
                item.write(tokens, &mut |piece| {
                    text.push_str(match piece {
                        Piece::Span(span) => &tokens.text()[span],
                        Piece::Text(text) => text,
                    });
                });
            }
            text
        }))
    }

    /// The paragraph with its translation, or nothing if there is no way to write it.
    fn write(
        &mut self,
        tokens: &Tokens<'_>,
        symbols: &Symbols,
        plan: &Plan,
        unit: &TextUnit<'_>,
        target: &TextFragment<'_>,
    ) -> Result<Option<Written>> {
        let size = tokens.bytes(&plan.region).len();
        let max_size = self.edits.room_to_repeat().saturating_add(size);
        let mut writer = Writer::new(tokens, symbols, self.locale, plan, &unit.source, max_size);
        // In a worksheet, all characters are text.
        match tokens.namespace(plan.region.start) == Namespace::SPREADSHEET {
            true => writer.special.clear(),
            false => {
                writer.special.extend(special_characters(self.config));
                writer.line_break = self.config.line_break;
            }
        }
        let outcome = writer.write(target)?;
        self.edits.repeat(writer.peak.saturating_sub(size));
        Ok(match outcome {
            Some(written) => {
                self.report_lost(unit, target);
                Some(written)
            }
            None => None,
        })
    }

    /// A translation with the text of the codes that the unit has, or nothing if codes that
    /// are there often make it too large.
    fn with_codes<'t>(
        &mut self,
        unit: &TextUnit<'_>,
        target: &'t TextFragment<'_>,
    ) -> Option<Cow<'t, str>> {
        if target.codes.is_empty() {
            return Some(Cow::Borrowed(&target.text));
        }
        let codes = unit.source.codes.iter();
        let size = target.text.len() + codes.map(|code| code.data.len()).sum::<usize>();
        let max_size = self.edits.room_to_repeat().saturating_add(size);
        let text = text_with_codes(unit.source.codes.iter(), target, max_size);
        self.edits.repeat(text.len().saturating_sub(size));
        (text.len() <= max_size).then_some(Cow::Owned(text))
    }

    fn report_lost(&mut self, unit: &TextUnit<'_>, target: &TextFragment<'_>) {
        if target.text.contains(is_forbidden) {
            self.report_issue(unit, IssueKind::LostCharacters);
        }
    }

    fn remove(&mut self, tokens: &Tokens<'_>, span: Range<usize>) {
        self.edits.replace(tokens.text(), span, false, |_| {});
    }

    fn report_issue(&mut self, unit: &TextUnit<'_>, kind: IssueKind) {
        let unit = unit.id.clone();
        self.report.issues.push(MergeIssue { unit, kind });
    }

    /// For older programs, a text box is there a second time, in a `Fallback`. If nothing is
    /// extracted from it, it has to go when the text at `place` changes. `texts` are the places
    /// of all text that is extracted from `outer`, in order.
    fn remove_fallbacks(
        &mut self,
        tokens: &Tokens<'_>,
        place: usize,
        outer: &Range<usize>,
        texts: &[usize],
    ) {
        let alternatives = self
            .alternatives
            .get_or_insert_with(|| Alternatives::find(tokens));
        for fallback in alternatives.take_fallbacks(place, outer) {
            // The text is extracted where a link goes from one paragraph to the next. What
            // comes after the end of `outer` has units that are not known yet.
            let next = texts.partition_point(|text| *text < fallback.start);
            let has_text = texts.get(next).is_some_and(|text| *text < fallback.end);
            if !has_text && fallback.end <= outer.end {
                self.remove(tokens, fallback);
            }
        }
    }

    /// Writes a property of the document.
    pub fn property(&mut self, text: &str, unit: &TextUnit<'_>) {
        let translations = self.translations;
        let target = translations.target_in(self.name, unit, self.report);
        let Some((target, _)) = target else {
            return;
        };
        if unit.span.is_empty() {
            return self.report_issue(unit, IssueKind::NotWritten);
        }
        self.report_lost(unit, &target);
        self.edits
            .replace(text, unit.span.clone(), false, |output| {
                if unit.unit_type.is_some() {
                    let text = target.text.replace(is_forbidden, "");
                    let text = text.replace("]]>", "]]]]><![CDATA[>");
                    output.push_str(&format!("<![CDATA[{text}]]>"));
                    return;
                }
                output.push_str(&escape_text(&target.text));
                for section in &unit.foreign {
                    output.push_span(section.clone());
                }
            });
    }
}

/// A text with that of its codes if they are among `codes`. If it is longer than `max_size`, the
/// rest can be missing.
pub(crate) fn text_with_codes<'c>(
    codes: impl Iterator<Item = &'c Code<'c>>,
    fragment: &TextFragment<'_>,
    max_size: usize,
) -> String {
    let known: HashSet<_> = codes.map(|code| (code.id, code.kind)).collect();
    let mut text = String::new();
    for part in fragment.parts() {
        text.push_str(match part {
            Part::Text(text) => text,
            Part::Code(code) if known.contains(&(code.id, code.kind)) => &code.data,
            Part::Code(_) => "",
        });
        if text.len() > max_size {
            break;
        }
    }
    text
}

/// The places of all text that is extracted as `units`, in order.
fn texts_of(tokens: &Tokens<'_>, units: &[PlacedUnit<'_>]) -> Vec<usize> {
    let mut texts = Vec::new();
    for unit in units {
        match &unit.place {
            UnitPlace::Paragraph(plan) | UnitPlace::Scattered(plan) => {
                let own = [plan.region.start].into_iter().chain(plan.texts());
                texts.extend(own.map(|token| tokens.span(token).start));
            }
            UnitPlace::Attribute { span, .. } | UnitPlace::Escaped(span) => texts.push(span.start),
            UnitPlace::Plain(start) => texts.push(tokens.span(*start).start),
        }
    }
    texts.sort_unstable();
    texts
}

/// The `AlternateContent` elements in the runs of a part, in order. Others are not here, as
/// the text in their copies has translations of its own.
struct Alternatives(Vec<Alternative>);

struct Alternative {
    span: Range<usize>,
    /// The number of the one around it.
    outer: Option<usize>,
    fallbacks: Vec<Range<usize>>,
    is_taken: bool,
}

impl Alternatives {
    fn find(tokens: &Tokens<'_>) -> Self {
        let mut found: Vec<Alternative> = Vec::new();
        // The last one around, and whether it is the innermost of all.
        let mut open: Vec<(Option<usize>, bool)> = Vec::new();
        // Whether each paragraph or run around is a run, as when they are read.
        let mut runs: Vec<bool> = Vec::new();
        for token in 0..tokens.len() {
            let (local, kind) = (tokens.local(token), tokens.kind(token));
            match tokens.namespace(token) {
                Namespace::COMPATIBILITY => {}
                Namespace::WORD | Namespace::DRAWING
                    if matches!(local, "p" | "rt" | "rubyBase" | "r") =>
                {
                    match kind {
                        Kind::Start => runs.push(local == "r"),
                        _ => drop(runs.pop()),
                    }
                    continue;
                }
                _ => continue,
            }
            let element = tokens.span(token).start..tokens.span(tokens.partner(token)).end;
            match (local, kind) {
                ("AlternateContent", Kind::Start) => {
                    let outer = open.last().and_then(|(outer, _)| *outer);
                    let is_in_run = runs.last() == Some(&true);
                    if is_in_run {
                        found.push(Alternative {
                            span: element,
                            outer,
                            fallbacks: Vec::new(),
                            is_taken: false,
                        });
                    }
                    let last = if is_in_run {
                        Some(found.len() - 1)
                    } else {
                        outer
                    };
                    open.push((last, is_in_run));
                }
                ("AlternateContent", _) => {
                    open.pop();
                }
                ("Fallback", Kind::Start) => {
                    if let Some(&(Some(around), true)) = open.last() {
                        found[around].fallbacks.push(element);
                    }
                }
                _ => {}
            }
        }
        Self(found)
    }

    /// The fallbacks for what is at `place`, as far as they are inside `outer`. Each is
    /// returned only once.
    fn take_fallbacks(&mut self, place: usize, outer: &Range<usize>) -> Vec<Range<usize>> {
        let mut taken = Vec::new();
        let before = self.0.partition_point(|found| found.span.start < place);
        let mut next = before.checked_sub(1);
        while let Some(found) = next.map(|number| &mut self.0[number]) {
            next = found.outer;
            if found.span.start < outer.start {
                break;
            }
            if found.span.end > place {
                if found.is_taken {
                    // Those around it are as well.
                    break;
                }
                found.is_taken = true;
                taken.append(&mut found.fallbacks);
            }
        }
        taken
    }
}

/// A piece of a paragraph as it is written.
enum Item {
    Tokens(Range<usize>),
    /// The start of a run that the original has, for other text.
    Run(usize),
    /// The same for one that the original does not have, or for a break in a drawing.
    NewRun(String),
    /// An element with text, or a break, and the name of the run that it has to be in.
    Content(String, String),
    /// The end of one of those.
    Close(String),
    /// Whole elements.
    Text(String),
}

/// What an item writes: a part of the original or something new.
enum Piece<'i> {
    Span(Range<usize>),
    Text(&'i str),
}

impl Item {
    fn push(&self, tokens: &Tokens<'_>, output: &mut Output<'_>) {
        self.write(tokens, &mut |piece| match piece {
            Piece::Span(span) => output.push_span(span),
            Piece::Text(text) => output.push_str(text),
        });
    }

    fn write(&self, tokens: &Tokens<'_>, output: &mut dyn FnMut(Piece<'_>)) {
        match self {
            Self::Tokens(range) if range.is_empty() => {}
            Self::Tokens(range) => {
                // The two ends of an empty element share a tag, and can be apart now.
                let (first, last) = (range.start, range.end - 1);
                if tokens.kind(first) == Kind::End && tokens.span(first).is_empty() {
                    output(Piece::Text(&format!("</{}>", tokens.full_name(first))));
                }
                let mut span = tokens.bytes(range);
                let is_open = tokens.kind(last) == Kind::Start
                    && tokens.span(tokens.partner(last)).is_empty();
                if is_open {
                    span.end -= "/>".len();
                }
                output(Piece::Span(span));
                if is_open {
                    output(Piece::Text(">"));
                }
            }
            Self::Run(start) => Self::Tokens(*start..*start + 1).write(tokens, output),
            Self::NewRun(name) => output(Piece::Text(&format!("<{name}>"))),
            Self::Close(name) => output(Piece::Text(&format!("</{name}>"))),
            Self::Text(text) | Self::Content(text, _) => output(Piece::Text(text)),
        }
    }
}

/// The element that starts at `start` with another text, which is not in runs. How to
/// pronounce the old text is left out.
fn plain(tokens: &Tokens<'_>, start: usize, text: &str) -> Vec<Item> {
    let end = tokens.partner(start);
    // The value of a cell can have this as well, according to Microsoft's own schema, but not
    // those of charts.
    let has_space = tokens.namespace(start) == Namespace::SPREADSHEET && is_loose(text);
    let space = if has_space { SPACE } else { "" };
    let text = escape_text(text);
    // The tag can say what its prefix means.
    let mut opening = Item::Tokens(start..start + 1);
    if !is_text_itself(tokens, start) {
        let name = format!("{}t", tokens.prefix_with_colon(start));
        let text = Item::Text(format!("<{name}{space}>{text}</{name}>"));
        return vec![opening, text, Item::Tokens(end..end + 1)];
    }
    if has_space {
        let tag = tokens.span(start);
        let mut attributes = tokens.attributes(start).flatten();
        let known = attributes
            .find(|attribute| (attribute.prefix, attribute.local) == ("xml", "space"))
            .map(|attribute| attribute.span);
        let after_name = tag.start + "<".len() + tokens.full_name(start).len();
        let (place, new) = match known {
            Some(value) => (value, "preserve"),
            None => (after_name..after_name, SPACE),
        };
        let text = tokens.text();
        let (before, after) = (&text[tag.start..place.start], &text[place.end..tag.end]);
        opening = Item::Text(format!("{before}{new}{after}"));
    }
    vec![opening, Item::Text(text), Item::Tokens(end..end + 1)]
}

/// Whether an element with this text has to say that its spaces count.
fn is_loose(text: &str) -> bool {
    text.starts_with(char::is_whitespace) || text.ends_with(char::is_whitespace)
}

const SPACE: &str = " xml:space=\"preserve\"";

/// Whether a run can have only one text, and has to have it.
fn has_one_text(namespace: Namespace) -> bool {
    matches!(namespace, Namespace::DRAWING | Namespace::SPREADSHEET)
}

/// The elements that can have runs in them.
const AROUND_RUNS: [&str; 17] = [
    "p",
    "hyperlink",
    "sdtContent",
    "smartTag",
    "fldSimple",
    "customXml",
    "ins",
    "del",
    "moveTo",
    "moveFrom",
    "dir",
    "bdo",
    "rt",
    "rubyBase",
    // In worksheets.
    "si",
    "is",
    "text",
];

struct Written {
    items: Vec<Item>,
    /// Whether the codes are not where the translation has them.
    is_misplaced: bool,
}

#[derive(Clone, Copy)]
enum Step<'w> {
    Text(&'w str),
    /// Text that a code of the unit stands for.
    Found(&'w str),
    /// A code by its place in the source.
    Code(usize),
}

impl<'w> Step<'w> {
    /// Its text, and how much of that can come from few bytes of the translation.
    fn text(self) -> Option<(&'w str, usize)> {
        match self {
            Self::Text(text) => Some((text, 0)),
            Self::Found(text) => Some((text, text.len())),
            Self::Code(_) => None,
        }
    }
}

/// What a part of a unit's text stands for.
enum Steps<'w, I> {
    One(Option<Step<'w>>),
    Many(I),
}

impl<'w, I: Iterator<Item = Step<'w>>> Iterator for Steps<'w, I> {
    type Item = Step<'w>;

    fn next(&mut self) -> Option<Step<'w>> {
        match self {
            Self::One(step) => step.take(),
            Self::Many(steps) => steps.next(),
        }
    }
}

/// What a code of a unit stands for. That is text if a rule found it.
fn steps_of(plan: &Plan, number: usize) -> Steps<'_, impl Iterator<Item = Step<'_>>> {
    let Some(before) = &plan.unprotected else {
        return Steps::One(Some(Step::Code(number)));
    };
    Steps::Many(before.parts(number).map(|part| match part {
        CodePart::Text(text) => Step::Found(text),
        CodePart::Code(number) => Step::Code(number),
    }))
}

/// A run that is open.
#[derive(Clone, Copy)]
struct OpenRun<'w> {
    /// The formatting that its text should have.
    origin: Option<&'w Origin>,
    /// The token that it starts with. A code can go on into another run.
    start: Option<usize>,
    has_text: bool,
}

/// Writes a paragraph with another text.
struct Writer<'w, 't> {
    tokens: &'w Tokens<'t>,
    symbols: &'w Symbols,
    locale: Option<&'w Locale>,
    plan: &'w Plan,
    source: &'w TextFragment<'w>,
    /// The characters that stand for elements. If the source has them as characters as
    /// well, they are only spaces that a program wrote as such.
    special: Vec<char>,
    /// The character that stands for a line break in the source, if there is one.
    line_break: Option<char>,
    items: Vec<Item>,
    /// How many bytes of the original the items copy.
    size: usize,
    max_size: usize,
    /// The largest size so far.
    peak: usize,
    run: Option<OpenRun<'w>>,
    /// The formatting of the codes that are open.
    formats: Vec<Option<&'w Origin>>,
    /// The start of the formatting of each run that was asked for, if it has any.
    formats_of_runs: HashMap<usize, Option<usize>>,
}

impl<'w, 't> Writer<'w, 't> {
    fn new(
        tokens: &'w Tokens<'t>,
        symbols: &'w Symbols,
        locale: Option<&'w Locale>,
        plan: &'w Plan,
        source: &'w TextFragment<'w>,
        max_size: usize,
    ) -> Self {
        let mut special = vec!['\n', '\u{2028}', '\t'];
        let text = match &plan.unprotected {
            Some(before) => before.text.as_str(),
            None => &source.text,
        };
        special.retain(|&c| !text.contains(c));
        Self {
            tokens,
            symbols,
            locale,
            special,
            line_break: None,
            plan,
            source,
            items: Vec::new(),
            size: 0,
            max_size,
            peak: 0,
            run: None,
            formats: Vec::new(),
            formats_of_runs: HashMap::new(),
        }
    }

    /// The paragraph with `target` for its text, or nothing if there is no way to write it.
    fn write(&mut self, target: &'w TextFragment<'w>) -> Result<Option<Written>> {
        let mut known: HashMap<(u32, CodeKind), usize> = HashMap::new();
        for (number, code) in self.source.codes.iter().enumerate() {
            known.entry((code.id, code.kind)).or_insert(number);
        }
        // A code can stand for many others, so the steps are not put into a list.
        let plan = self.plan;
        let steps = target.parts().flat_map(|part| match part {
            Part::Text(text) => Steps::One(Some(Step::Text(text))),
            Part::Code(code) => match known.get(&(code.id, code.kind)) {
                Some(&number) => steps_of(plan, number),
                None => Steps::One(None),
            },
        });
        let Some(items) = self.items(steps)? else {
            return Ok(None);
        };
        if self.is_sound(&items)? {
            return Ok(Some(Written {
                items,
                is_misplaced: self.plan.is_displaced,
            }));
        }
        // All codes as in the source, and the text in one piece.
        let codes = &self.source.codes;
        let before = codes.iter().position(|code| code.offset > 0);
        let before = match self.source.text.is_empty() {
            // The source can consist of codes only.
            true => codes.len(),
            false => before.unwrap_or(codes.len()),
        };
        let steps = (0..before).flat_map(|number| steps_of(plan, number));
        let steps = steps.chain([Step::Text(&target.text)]);
        let steps = steps.chain((before..codes.len()).flat_map(|number| steps_of(plan, number)));
        let Some(items) = self.items(steps)? else {
            return Ok(None);
        };
        Ok(match self.is_sound(&items)? {
            true => Some(Written {
                items,
                is_misplaced: true,
            }),
            false => None,
        })
    }

    /// The whole paragraph, or nothing if it is too large.
    fn items(&mut self, steps: impl IntoIterator<Item = Step<'w>>) -> Result<Option<Vec<Item>>> {
        let plan = self.plan;
        self.size = 0;
        self.formats.clear();
        self.copy(&plan.start);
        let mut is_used = vec![false; plan.codes.len()];
        let mut steps = steps.into_iter().peekable();
        while let Some(step) = steps.next() {
            match step {
                Step::Text(text) | Step::Found(text) => {
                    let mut text = Cow::Borrowed(text);
                    self.size += step.text().map_or(0, |(_, size)| size);
                    while self.size <= self.max_size
                        && let Some((more, size)) = steps.peek().and_then(|step| step.text())
                    {
                        text.to_mut().push_str(more);
                        self.size += size;
                        steps.next();
                    }
                    self.text(&text)?;
                }
                Step::Code(number) => {
                    let Some(code) = plan.codes.get(number) else {
                        continue;
                    };
                    // Marks have numbers, so they cannot be there twice.
                    let is_repeated = std::mem::replace(&mut is_used[number], true);
                    self.code(code, !is_repeated)?;
                    // Even one that writes nothing takes some time.
                    self.size += usize::from(is_repeated);
                }
            }
            self.peak = self.peak.max(self.size);
            if self.size > self.max_size {
                self.items.clear();
                self.run = None;
                return Ok(None);
            }
        }
        self.close_run();
        for (code, _) in plan
            .codes
            .iter()
            .zip(is_used)
            .filter(|(_, is_used)| !is_used)
        {
            self.copy(&code.silent);
        }
        self.copy(&plan.end);
        Ok(Some(std::mem::take(&mut self.items)))
    }

    fn push_tokens(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.size += self.tokens.bytes(&range).len();
            self.items.push(Item::Tokens(range));
        }
    }

    fn copy(&mut self, source: &Source) {
        source.ranges().for_each(|range| self.push_tokens(range));
    }

    fn code(&mut self, code: &'w CodeSource, is_first: bool) -> Result<()> {
        if !code.silent.is_empty() && is_first {
            self.close_run();
            self.copy(&code.silent);
        }
        if !code.source.is_empty() {
            match code.role {
                Role::InRun => self.open_run()?,
                _ => self.close_run(),
            }
            match code.role {
                Role::InRun => self.part_of_run(&code.source)?,
                _ => self.copy(&code.source),
            }
        }
        match &code.role {
            Role::OpenFormat(origin) | Role::OpenContainer(origin) => {
                self.formats.push(origin.as_deref());
            }
            Role::CloseFormat | Role::CloseContainer => {
                self.formats.pop();
            }
            Role::InRun | Role::Between => {}
        }
        Ok(())
    }

    /// Copies a code in a run. A field can begin in one run and end in another, which is then
    /// the one that text goes to.
    fn part_of_run(&mut self, source: &Source) -> Result<()> {
        let tokens = self.tokens;
        let has_one_text = |start| has_one_text(tokens.namespace(start));
        let full = self.run.filter(|run| run.has_text);
        if full.is_some_and(|run| has_one_text(run.start.unwrap_or(self.plan.region.start))) {
            let all = source.ranges().flatten();
            let mut own = all.take_while(|&token| tokens.local(token) != "r");
            if own.any(|token| tokens.starts(token, "t")) {
                self.split_run()?;
            }
        }
        let mut open: Vec<(usize, bool)> = Vec::new();
        for token in source.ranges().flatten() {
            match (tokens.kind(token), tokens.local(token)) {
                (Kind::Start, "r") => open.push((token, false)),
                (Kind::Start, "t") => match (open.last_mut(), &mut self.run) {
                    (Some((_, has_text)), _) => *has_text = true,
                    (None, Some(run)) => run.has_text = true,
                    _ => {}
                },
                (Kind::End, "r") => {
                    if open.pop().is_none() {
                        self.end_text();
                    }
                }
                _ => {}
            }
        }
        let Some((run, (start, has_text))) = self.run.as_mut().zip(open.pop()) else {
            self.copy(source);
            return Ok(());
        };
        run.start = Some(start);
        run.has_text = has_text;
        let locale = self.locale.filter(|locale| locale.changes_runs());
        let locale = locale.filter(|_| tokens.namespace(start) == Namespace::WORD);
        let format = self.format_of(start);
        for range in source.ranges() {
            // What was between the start of the run and its formatting can be gone.
            let place = format.map_or(start, |format| tokens.partner(format));
            let is_here = range.contains(&place) && range.start <= format.unwrap_or(start);
            let Some(locale) = locale.filter(|_| is_here) else {
                self.push_tokens(range);
                continue;
            };
            match format {
                Some(format) => {
                    self.push_tokens(range.start..format);
                    let changes = locale.change_run(tokens, format)?;
                    self.properties(format, None, None, &changes);
                    self.push_tokens(tokens.partner(format) + 1..range.end);
                }
                None => {
                    self.push_tokens(range.start..start + 1);
                    let prefix = tokens.prefix_with_colon(start);
                    let mark = locale.new_mark(prefix);
                    let mark = mark.map(|mark| format!("<{prefix}rPr>{mark}</{prefix}rPr>"));
                    self.items.extend(mark.map(Item::Text));
                    self.push_tokens(start + 1..range.end);
                }
            }
        }
        Ok(())
    }

    /// The prefix that elements have here, with its colon.
    fn prefix(&self, origin: Option<&Origin>) -> &'t str {
        let token = origin.map_or(self.plan.region.start, |origin| origin.run);
        self.tokens.prefix_with_colon(token)
    }

    /// Makes sure that a run with the right formatting is open.
    fn open_run(&mut self) -> Result<()> {
        let origin = self.formats.last().copied().flatten();
        let origin = match self.formats.is_empty() {
            true => self.plan.base.as_deref(),
            false => origin,
        };
        if let Some(open) = self.run {
            if open.origin.map(|open| open.run) == origin.map(|origin| origin.run) {
                return Ok(());
            }
            self.close_run();
        }
        self.run = Some(OpenRun {
            origin,
            start: origin.map(|origin| origin.run),
            has_text: false,
        });
        match origin {
            Some(origin) => {
                self.items.push(Item::Run(origin.run));
                self.size += self.tokens.span(origin.run).len();
                self.format(origin)
            }
            None => {
                let prefix = self.prefix(None);
                self.items.push(Item::NewRun(format!("{prefix}r")));
                let is_word = self.tokens.namespace(self.plan.region.start) == Namespace::WORD;
                let mark = self.locale.filter(|_| is_word);
                let mark = mark.and_then(|locale| locale.new_mark(prefix));
                let format = mark.map(|mark| format!("<{prefix}rPr>{mark}</{prefix}rPr>"));
                self.items.extend(format.map(Item::Text));
                Ok(())
            }
        }
    }

    /// Writes the formatting of a run.
    fn format(&mut self, origin: &Origin) -> Result<()> {
        let tokens = self.tokens;
        let locale = self.locale.filter(|locale| locale.changes_runs());
        let changes = match (locale, origin.format) {
            (Some(locale), Some(format)) => locale.change_run(tokens, format)?,
            _ => Changes::default(),
        };
        let place = origin.format.unwrap_or(origin.run);
        let prefix = tokens.prefix_with_colon(place);
        // Attributes without a prefix are in no namespace, unlike elements.
        let for_attributes = match prefix {
            "" => tokens.prefix_for(place, tokens.namespace(place)),
            prefix => Some(prefix.to_owned()),
        };
        let fonts = origin.fonts.as_ref().zip(for_attributes);
        let Some(format) = origin.format else {
            let fonts = fonts.map(|(fonts, of)| fonts.attributes(tokens, None, self.symbols, &of));
            let fonts = fonts.transpose()?;
            let fonts = fonts.map(|attributes| format!("<{prefix}rFonts{attributes}/>"));
            let is_word = tokens.namespace(origin.run) == Namespace::WORD;
            let mark = locale.filter(|_| is_word);
            let mark = mark.and_then(|locale| locale.new_mark(prefix));
            if fonts.is_some() || mark.is_some() {
                let properties = [fonts, mark].map(Option::unwrap_or_default).concat();
                self.items.push(Item::Text(format!(
                    "<{prefix}rPr>{properties}</{prefix}rPr>"
                )));
            }
            return Ok(());
        };
        let mut new_fonts = None;
        let mut old_fonts = None;
        if let Some((fonts, of)) = fonts {
            old_fonts = children(tokens, format).find(|&child| tokens.starts(child, "rFonts"));
            // The style comes first, then the fonts, then the rest.
            let style = children(tokens, format).next();
            let style = style.filter(|&child| tokens.starts(child, "rStyle"));
            let after = style.map_or(format + 1, |style| tokens.partner(style) + 1);
            let attributes = fonts.attributes(tokens, old_fonts, self.symbols, &of)?;
            new_fonts = Some((
                old_fonts.unwrap_or(after),
                format!("<{prefix}rFonts{attributes}/>"),
            ));
        }
        self.properties(format, old_fonts, new_fonts, &changes);
        Ok(())
    }

    /// Writes the properties that start at `format`, with other fonts at some place.
    fn properties(
        &mut self,
        format: usize,
        old_fonts: Option<usize>,
        mut new_fonts: Option<(usize, String)>,
        changes: &Changes,
    ) {
        let tokens = self.tokens;
        let end = tokens.partner(format);
        if new_fonts.is_none() && changes.is_empty() {
            return self.push_tokens(format..end + 1);
        }
        self.push_tokens(format..format + 1);
        let mut token = format + 1;
        loop {
            let fonts = new_fonts.take_if(|(place, _)| *place == token);
            self.items.extend(fonts.map(|(_, xml)| Item::Text(xml)));
            let added = changes.before(token).map(str::to_owned);
            self.items.extend(added.map(Item::Text));
            if token == end {
                break;
            }
            let last = match tokens.kind(token) {
                Kind::Start => tokens.partner(token),
                _ => token,
            };
            if old_fonts != Some(token) && !changes.removed.contains(&token) {
                self.push_tokens(token..last + 1);
            }
            token = last + 1;
        }
        self.push_tokens(end..end + 1);
    }

    /// Makes sure that the open run has a text if it needs one.
    fn end_text(&mut self) {
        let Some(run) = self.run.as_mut().filter(|run| !run.has_text) else {
            return;
        };
        let start = run.start.unwrap_or(self.plan.region.start);
        if has_one_text(self.tokens.namespace(start)) {
            run.has_text = true;
            let prefix = self.tokens.prefix_with_colon(start);
            self.items
                .push(Item::Content(format!("<{prefix}t/>"), format!("{prefix}r")));
        }
    }

    /// The formatting of the run that starts at `start`. There can be much in a run, and many
    /// texts.
    fn format_of(&mut self, start: usize) -> Option<usize> {
        let tokens = self.tokens;
        let find = || children(tokens, start).find(|&child| tokens.starts(child, "rPr"));
        *self.formats_of_runs.entry(start).or_insert_with(find)
    }

    fn close_run(&mut self) {
        self.end_text();
        let Some(run) = self.run.take() else {
            return;
        };
        self.items.push(match run.start {
            Some(start) => {
                let end = self.tokens.partner(start);
                Item::Tokens(end..end + 1)
            }
            None => Item::Close(format!("{}r", self.prefix(None))),
        });
    }

    fn text(&mut self, text: &str) -> Result<()> {
        let mut rest = text;
        while let Some(at) = rest.find(|c| self.special.contains(&c)) {
            let (line, after) = rest.split_at(at);
            let character = after.chars().next().unwrap_or_default();
            rest = &after[character.len_utf8()..];
            self.line(line)?;
            self.special(character)?;
        }
        self.line(rest)
    }

    /// Opens a run for text, and returns the token whose namespace the text has.
    fn run_for_text(&mut self) -> Result<usize> {
        self.open_run()?;
        let start = self.run.and_then(|run| run.start);
        Ok(start.unwrap_or(self.plan.region.start))
    }

    /// Writes text without special characters.
    fn line(&mut self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let run = self.run_for_text()?;
        let is_drawing = self.tokens.namespace(run) == Namespace::DRAWING;
        if has_one_text(self.tokens.namespace(run)) && self.run.is_some_and(|run| run.has_text) {
            self.split_run()?;
        }
        if let Some(run) = &mut self.run {
            run.has_text = true;
        }
        // DrawingML always keeps spaces.
        let space = match is_loose(text) && !is_drawing {
            true => SPACE,
            false => "",
        };
        let prefix = self.tokens.prefix_with_colon(run);
        let text = escape_text(text);
        let text = format!("<{prefix}t{space}>{text}</{prefix}t>");
        self.items.push(Item::Content(text, format!("{prefix}r")));
        Ok(())
    }

    /// Ends the open run and begins another one like it.
    fn split_run(&mut self) -> Result<()> {
        match self.run.and_then(|run| run.start) {
            Some(start) => self.next_run(start, false),
            None => {
                self.close_run();
                self.open_run()
            }
        }
    }

    /// Ends the run in a drawing that started like the one at `start`, and begins another one
    /// like it, after a line break if `has_break`.
    fn next_run(&mut self, start: usize, has_break: bool) -> Result<()> {
        let Some(run) = self.run else {
            return Ok(());
        };
        let like = Origin {
            run: start,
            format: self.format_of(start),
            fonts: None,
        };
        self.close_run();
        if has_break {
            self.line_break(&like)?;
        }
        self.items.push(Item::Run(start));
        self.size += self.tokens.span(start).len();
        self.run = Some(OpenRun {
            has_text: false,
            ..run
        });
        self.format(&like)
    }

    /// Writes a line break in a drawing, which has the formatting of a run.
    fn line_break(&mut self, like: &Origin) -> Result<()> {
        let prefix = self.prefix(Some(like));
        self.items.push(Item::NewRun(format!("{prefix}br")));
        self.format(like)?;
        self.items.push(Item::Close(format!("{prefix}br")));
        Ok(())
    }

    fn special(&mut self, character: char) -> Result<()> {
        let is_tab = character == '\t' && self.line_break != Some('\t');
        let origin = match self.formats.last() {
            Some(origin) => *origin,
            None => self.plan.base.as_deref(),
        };
        let own = origin.map(|origin| origin.run);
        // A code can have left another run open.
        let open = self
            .run
            .filter(|run| run.origin.map(|origin| origin.run) == own);
        let open = open.and_then(|run| run.start);
        let start = open.or(own).unwrap_or(self.plan.region.start);
        if self.tokens.namespace(start) != Namespace::DRAWING {
            let run = self.run_for_text()?;
            let run = format!("{}r", self.tokens.prefix_with_colon(run));
            let name = if is_tab { "tab" } else { "br" };
            // A run of a formula has these from Word as well.
            let element = format!("<{}{name}/>", self.prefix(origin));
            self.items.push(Item::Content(element, run));
            return Ok(());
        }
        if is_tab {
            return self.line("\t");
        }
        if let Some(start) = open.filter(|_| open != own) {
            return self.next_run(start, true);
        }
        self.close_run();
        match origin {
            Some(origin) => self.line_break(origin),
            None => {
                let prefix = self.prefix(None);
                self.items.push(Item::NewRun(format!("{prefix}br")));
                self.items.push(Item::Close(format!("{prefix}br")));
                Ok(())
            }
        }
    }

    /// Whether the paragraph is as well-formed as it was before, with all ends of its elements
    /// and fields.
    fn is_sound(&mut self, items: &[Item]) -> Result<bool> {
        let region = [Item::Tokens(self.plan.region.clone())];
        let (Some(found), Some(old)) = (self.shape(items)?, self.shape(&region)?) else {
            return Ok(false);
        };
        if (&found.ends, &found.starts) != (&old.ends, &old.starts) {
            return Ok(false);
        }
        // Some documents have text in odd places to begin with.
        if found.misfits > old.misfits {
            return Ok(false);
        }
        let fields = found.fields;
        if fields == Fields::default() && old.fields == Fields::default() {
            return Ok(true);
        }
        let codes = (0..self.plan.codes.len()).map(Step::Code);
        let Some(in_place) = self.items(codes)? else {
            return Ok(false);
        };
        let in_place = self.shape(&in_place)?;
        Ok(in_place.is_some_and(|in_place| {
            let old = in_place.fields;
            (fields.open, fields.least) == (old.open, old.least)
                && fields.crossing <= old.crossing
                && fields.nested <= old.nested
        }))
    }

    /// How the elements go together, or nothing if they do not: if tags are crossed, or if an
    /// element is where its prefixes mean something else.
    fn shape<'a>(&'a self, items: &'a [Item]) -> Result<Option<Shape<'a>>> {
        let tokens = self.tokens;
        let mut scope = tokens.scope_around(self.plan.region.start);
        let mut open: Vec<OpenElement<'_>> = Vec::new();
        let mut shape = Shape::default();
        // How many elements are around each.
        let mut paragraphs: HashMap<usize, usize> = HashMap::new();
        for item in items {
            let range = match item {
                Item::Tokens(range) => range.clone(),
                Item::Run(start) => *start..*start + 1,
                Item::NewRun(name) => {
                    let is_misfit = !holds_runs(&open);
                    shape.misfits += usize::from(is_misfit);
                    open.push(OpenElement {
                        name,
                        is_paragraph: false,
                        scope,
                        fields: None,
                        holds_runs: false,
                    });
                    continue;
                }
                Item::Close(name) => {
                    match open.pop() {
                        Some(start) if start.name == name => scope = start.scope,
                        Some(_) => return Ok(None),
                        None => shape.ends.push(name),
                    }
                    continue;
                }
                Item::Content(_, run) => {
                    let is_misfit = open.last().is_none_or(|parent| parent.name != run);
                    shape.misfits += usize::from(is_misfit);
                    continue;
                }
                Item::Text(_) => continue,
            };
            for token in range {
                let name = tokens.full_name(token);
                match tokens.kind(token) {
                    Kind::Start => {
                        if !tokens.is_known_in(tokens.scope_around(token), scope) {
                            return Ok(None);
                        }
                        let is_run = tokens.local(token) == "r";
                        let is_misfit = match tokens.namespace(token) {
                            Namespace::WORD | Namespace::DRAWING => match tokens.local(token) {
                                "r" => !holds_runs(&open),
                                "t" => open.last().is_some_and(|parent| parent.local() != "r"),
                                _ => false,
                            },
                            _ => false,
                        };
                        shape.misfits += usize::from(is_misfit);
                        self.count_fields(token, &mut shape.fields)?;
                        let holds_runs = match tokens.local(token) {
                            // These can be around anything.
                            "AlternateContent" | "Choice" | "Fallback" => holds_runs(&open),
                            local => AROUND_RUNS.contains(&local),
                        };
                        let is_paragraph = tokens.local(token) == "p";
                        if is_paragraph {
                            paragraphs.insert(token, open.len());
                        }
                        open.push(OpenElement {
                            name,
                            is_paragraph,
                            scope,
                            holds_runs,
                            // A run only has a part of a field in any case.
                            fields: (!is_run).then_some(shape.fields.open),
                        });
                        scope = tokens.scope(token);
                    }
                    Kind::End => match open.pop() {
                        Some(start) if start.name == name => {
                            // Paragraphs next to each other can be one now, but not one in
                            // a text box and another one around it.
                            let other = paragraphs.get(&tokens.partner(token));
                            let is_mixed = start.is_paragraph
                                && other.is_some_and(|depth| *depth != open.len());
                            shape.misfits += usize::from(is_mixed);
                            scope = start.scope;
                            let is_crossing =
                                start.fields.is_some_and(|open| open != shape.fields.open);
                            shape.fields.crossing += usize::from(is_crossing);
                        }
                        Some(_) => return Ok(None),
                        None => {
                            shape.ends.push(name);
                            scope = tokens.scope_around(token);
                        }
                    },
                    _ => {}
                }
            }
        }
        shape.starts = open.into_iter().map(|start| start.name).collect();
        Ok(Some(shape))
    }

    fn count_fields(&self, token: usize, fields: &mut Fields) -> Result<()> {
        if self.tokens.local(token) != "fldChar" {
            return Ok(());
        }
        let namespace = self.tokens.namespace(token);
        let mark = self.tokens.attribute(token, namespace, "fldCharType")?;
        match mark.as_deref() {
            Some("begin") => {
                fields.nested += usize::from(fields.open > 0);
                fields.open += 1;
            }
            Some("end") => fields.open -= 1,
            _ => {}
        }
        fields.least = fields.least.min(fields.open);
        Ok(())
    }
}

struct OpenElement<'a> {
    name: &'a str,
    is_paragraph: bool,
    /// Which prefixes are known around it.
    scope: u32,
    /// How many fields were open at its start, if that matters.
    fields: Option<i32>,
    /// Whether a run can be directly in it.
    holds_runs: bool,
}

impl OpenElement<'_> {
    fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or_default()
    }
}

/// Whether a run can be in the last of these. The paragraph is around the first.
fn holds_runs(open: &[OpenElement<'_>]) -> bool {
    open.last().is_none_or(|last| last.holds_runs)
}

/// What the start of a paragraph shares with its end.
#[derive(Debug, Default, PartialEq, Eq)]
struct Shape<'a> {
    /// The ends without a start, and the starts without an end. A paragraph whose end is
    /// deleted can go on in another table cell, and one with text next to a text box ends
    /// in the box.
    ends: Vec<&'a str>,
    starts: Vec<&'a str>,
    fields: Fields,
    /// How many runs and texts are where none can be, and paragraphs have the end of another.
    misfits: usize,
}

/// How the fields in a paragraph go with its elements.
#[derive(Debug, Default, PartialEq, Eq)]
struct Fields {
    /// How many are open at the end, and the least there are on the way.
    open: i32,
    least: i32,
    /// How many elements contain only one end of a field.
    crossing: usize,
    /// How many begin inside of another one.
    nested: usize,
}

/// The characters that stand for elements in the source as well.
fn special_characters(config: &WordConfig) -> impl Iterator<Item = char> {
    let tab = config.tabs_are_text.then_some('\t');
    tab.into_iter().chain(config.line_break)
}

/// Whether XML cannot have a character, not even as a reference.
pub(crate) fn is_forbidden(character: char) -> bool {
    let is_control = character < ' ' && !matches!(character, '\t' | '\n' | '\r');
    is_control || matches!(character, '\u{fffe}' | '\u{ffff}')
}

pub(crate) fn escape_text(text: &str) -> String {
    let text = text.replace(is_forbidden, "");
    // Otherwise it would be read as a line feed.
    quick_xml::escape::partial_escape(text).replace('\r', "&#13;")
}

pub(crate) fn escape_attribute(text: &str) -> String {
    let text = text.replace(is_forbidden, "");
    let text = escape(text).replace('\r', "&#13;");
    text.replace('\n', "&#10;").replace('\t', "&#9;")
}
