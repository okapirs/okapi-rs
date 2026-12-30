use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use crate::language::{is_right_to_left, same_language};
use crate::{
    Checker, Code, CodeKind, CodeOrder, Event, Filter, FilterError, Place, Property, PropertyKind,
    Replacement, ReplacementPart, ResourceId, Site, Subdocument, TextFragment, TextUnit,
};

/// How much repeated codes may add to a document, if ten times its size is less. Codes
/// can hold units with codes of their own, so a few lines could ask for any amount.
const MAX_REPEATED: usize = 10_000_000;

/// How much a merge may read to find the translations that a document cannot have, if fifty
/// times its size is less.
const MAX_CHECKED: usize = 200_000_000;

/// What a translated file says about one text unit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranslatedUnit {
    pub source: TextFragment<'static>,
    pub target: Option<TextFragment<'static>>,
}

/// The content of a translated file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Translations {
    /// Without both languages, a merge leaves language tags alone.
    pub source_language: Option<String>,
    pub target_language: Option<String>,
    /// Keyed by unit id.
    pub units: HashMap<String, TranslatedUnit>,
    /// Units whose id is there in several files, by the name of the file and the id. They are not
    /// in `units`.
    pub repeated: HashMap<String, HashMap<String, TranslatedUnit>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IssueKind {
    /// The translated file was made from a different source text.
    SourceChanged,
    /// The target is empty although the source is not. It is written as empty.
    EmptyTarget,
    /// The translation lost an inline code, which has this id in the translated file.
    MissingCode(String),
    /// The translation has an inline code the source does not have.
    UnknownCode(String),
    /// The translation repeats an inline code.
    RepeatedCode(String),
    /// The translation has other segments than the document, which can also describe them
    /// somewhere else. They are written as the translation has them.
    SegmentsChanged,
    /// The document does not allow the inline codes where the translation has them. An
    /// example is the end of an element that began in another unit, before the end of one
    /// that is inside it. In HTML the codes are written as they are. XML has them in the order
    /// of the source, after the whole text, and Office documents where the source has them,
    /// after or before it.
    MisplacedCodes,
    /// The document cannot hold some characters of the translation, such as control
    /// characters. They are left out.
    LostCharacters,
    /// The document cannot have the translation, as with a name that is too long, or the text is
    /// spread over it in a way that a merge cannot write. It keeps its source text.
    NotWritten,
    /// Two columns of a table, or two worksheets, cannot have the same name, so a number was
    /// added to the translation of this one.
    NumberAdded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeIssue {
    pub unit: ResourceId,
    pub kind: IssueKind,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeReport {
    pub units: usize,
    /// Units without a target, which keep their source text.
    pub untranslated: usize,
    /// Suspicious translations. They are written anyway; the caller decides.
    pub issues: Vec<MergeIssue>,
}

impl Translations {
    /// The translation of `unit`, if it differs from the source, with the codes as they are
    /// in the unit. Says as well whether it repeats any. Counts the unit in `report`.
    pub fn target_of<'t>(
        &'t self,
        unit: &'t TextUnit<'_>,
        report: &mut MergeReport,
    ) -> Option<(TextFragment<'t>, bool)> {
        self.target_in("", unit, report)
    }

    /// Like [`target_of`](Self::target_of) for a unit of a document with several files. Other
    /// files can have one with the same id.
    pub fn target_in<'t>(
        &'t self,
        file: &str,
        unit: &'t TextUnit<'_>,
        report: &mut MergeReport,
    ) -> Option<(TextFragment<'t>, bool)> {
        report.units += 1;
        let id = unit.id.to_string();
        let repeated = || self.repeated.get(file)?.get(&id);
        let translated = self.units.get(&id).or_else(repeated);
        let Some((translated, target)) = translated.and_then(|t| Some((t, t.target.as_ref()?)))
        else {
            report.untranslated += 1;
            return None;
        };
        if !same_content(&unit.source, &translated.source) {
            report.issues.push(MergeIssue {
                unit: unit.id.clone(),
                kind: IssueKind::SourceChanged,
            });
        }
        (!same_content(&unit.source, target))
            .then(|| restore_codes(unit, target, &mut report.issues))
    }
}

/// Rebuilds `original` with the targets of `translations`.
///
/// Everything outside the changed texts is copied from `original` byte for byte,
/// including texts whose translation equals the source. Language tags that name the
/// source language change to the target language, and the text direction with them.
pub fn merge(
    filter: &dyn Filter,
    original: &str,
    translations: &Translations,
) -> Result<(String, MergeReport), FilterError> {
    let edits = Edits::new(original);
    let mut layers = Layers {
        outer: Vec::new(),
        inner: Layer {
            filter,
            site: Site::new(Place::Content, 0..original.len()),
            original: original.into(),
            edits,
            changed: Vec::new(),
        },
        unreadable: None,
        budget: budget(original),
    };
    let mut report = MergeReport::default();
    filter.extract(original, &mut |event| match event {
        Event::TextUnit(unit) => {
            if let Some((target, repeats)) = translations.target_of(&unit, &mut report) {
                let issues = &mut report.issues;
                let (target, is_whole) = with_characters(target, layers.characters());
                if !is_whole {
                    issues.push(MergeIssue {
                        unit: unit.id.clone(),
                        kind: IssueKind::LostCharacters,
                    });
                }
                let changed = (unit.span.clone(), unit.id.clone());
                layers.inner.changed.push(changed);
                layers.inner.replace_unit(&unit, target, repeats, issues);
            }
        }
        Event::Property(property) => {
            let Layer {
                original, edits, ..
            } = &mut layers.inner;
            if let Some(value) = translate_property(original, &property, translations) {
                edits.replace(original, property.span, false, |output| {
                    output.push_str(&value)
                });
            }
        }
        Event::StartSubdocument(document) => layers.enter(document),
        Event::EndSubdocument => layers.leave(&mut report.issues),
        Event::StartGroup(_) | Event::EndGroup | Event::DocumentPart => {}
    })?;
    while !layers.outer.is_empty() {
        layers.leave(&mut report.issues);
    }
    if let Some(filter) = layers.unreadable {
        let message = format!("documents inside those of {filter}");
        return Err(FilterError::Unsupported(message));
    }
    let Layer {
        original,
        mut edits,
        changed,
        ..
    } = layers.inner;
    let (merged, left_out) = edits.apply_checked(&original, filter.checker(&original))?;
    let known = report.issues.iter();
    let known = known.filter(|issue| issue.kind == IssueKind::NotWritten);
    let mut known: HashSet<_> = known.map(|issue| issue.unit.clone()).collect();
    for (span, unit) in changed {
        if edit_with(&left_out, &span).is_some() && known.insert(unit.clone()) {
            let kind = IssueKind::NotWritten;
            report.issues.push(MergeIssue { unit, kind });
        }
    }
    Ok((merged, report))
}

/// The document that is being merged and those around it.
struct Layers<'f, 'a> {
    outer: Vec<Layer<'f, 'a>>,
    inner: Layer<'f, 'a>,
    /// A filter that sent an inner document without a [`Filter::embedding`] for it.
    unreadable: Option<&'static str>,
    /// For the search for broken changes in all inner documents.
    budget: usize,
}

struct Layer<'f, 'a> {
    filter: &'f dyn Filter,
    /// Where the document is in the one around it.
    site: Site,
    original: Cow<'a, str>,
    edits: Edits,
    /// The changed units, and where they are.
    changed: Vec<(Range<usize>, ResourceId)>,
}

impl<'a> Layers<'_, 'a> {
    /// Which characters all documents around a unit can have.
    fn characters(&self) -> Option<fn(char) -> bool> {
        let mut layers = self.outer.iter().chain([&self.inner]);
        layers.find_map(|layer| layer.filter.characters())
    }

    fn enter(&mut self, document: Subdocument<'a>) {
        let outer = &self.inner;
        let embedding = outer.filter.embedding();
        if embedding.is_none() {
            self.unreadable = Some(outer.filter.id());
        }
        let filter = embedding.map_or(outer.filter, |embedding| {
            embedding.filter(document.site.place)
        });
        let edits = Edits {
            written: Written::default(),
            list: BTreeMap::new(),
            ..outer.edits
        };
        let inner = Layer {
            filter,
            site: document.site,
            original: document.content,
            edits,
            changed: Vec::new(),
        };
        self.outer.push(std::mem::replace(&mut self.inner, inner));
    }

    fn leave(&mut self, issues: &mut Vec<MergeIssue>) {
        let Some(outer) = self.outer.pop() else {
            return;
        };
        let inner = std::mem::replace(&mut self.inner, outer);
        let Layer {
            filter,
            original,
            edits,
            changed,
            ..
        } = &mut self.inner;
        let Layer {
            filter: inner_filter,
            site,
            original: content,
            edits: mut inner_edits,
            changed: units,
        } = inner;
        edits.repeated = inner_edits.repeated;
        if edits.repeated > edits.max_repeated {
            return;
        }
        let broken = match inner_filter.checker(&content) {
            Some(checker) => {
                let budget = &mut self.budget;
                inner_edits.leave_out(&content, checker, budget).1
            }
            None => Vec::new(),
        };
        let changes = inner_edits.into_replacements();
        let mut places: Vec<_> = changes.iter().map(|change| change.span.clone()).collect();
        let mut left_out = Vec::new();
        let mut replacements = Vec::new();
        if let (Some(embedding), false) = (filter.embedding(), changes.is_empty()) {
            (replacements, left_out) = embedding.replace(original, &site, &content, &changes);
            left_out.sort_unstable_by_key(|span| (span.start, span.end));
            places.retain(|place| {
                let place = (place.start, place.end);
                let found = left_out.binary_search_by_key(&place, |span| (span.start, span.end));
                found.is_err()
            });
        }
        let is_whole = replacements.len() != places.len();
        for (span, unit) in units {
            if edit_with(&broken, &span)
                .or(edit_with(&left_out, &span))
                .is_some()
            {
                let kind = IssueKind::NotWritten;
                issues.push(MergeIssue { unit, kind });
            } else if let Some(index) = edit_with(&places, &span) {
                let place = match is_whole {
                    true => site.span.clone(),
                    false => replacements[index].span.clone(),
                };
                changed.push((place, unit));
            }
        }
        for Replacement { span, content } in replacements {
            edits.replace(original, span, true, |output| {
                for part in content {
                    match part {
                        ReplacementPart::Text(text) => output.push_str(&text),
                        ReplacementPart::Copy(span) => output.push_span(span),
                    }
                }
            });
        }
    }
}

impl Layer<'_, '_> {
    fn replace_unit<'t>(
        &mut self,
        unit: &'t TextUnit<'_>,
        mut target: TextFragment<'t>,
        repeats: bool,
        issues: &mut Vec<MergeIssue>,
    ) {
        let source = &unit.source;
        let places = |text: &TextFragment<'_>| {
            let codes = text.codes.iter();
            codes.map(|code| code.span.clone()).collect::<Vec<_>>()
        };
        let is_reordered = places(source) != places(&target);
        let mut is_misplaced = !keeps_outer_codes(unit, &target);
        if is_reordered && !is_misplaced {
            let (before, after) = (Nesting::of(source), Nesting::of(&target));
            is_misplaced = match unit.code_order {
                CodeOrder::Free => !after.resembles(&before),
                CodeOrder::Nested => !after.replaces(&before),
                CodeOrder::Fixed => true,
            };
        }
        let (first, last) = unit.outer_codes;
        // Foreign parts can go before the codes that begin here or later.
        let mut follow = 0;
        if is_misplaced && unit.code_order != CodeOrder::Free {
            if first + last > source.codes.len() {
                let unit = unit.id.clone();
                let kind = IssueKind::NotWritten;
                return issues.push(MergeIssue { unit, kind });
            }
            let after = target.text.len();
            let codes = source.codes.iter().map(Code::borrowed).enumerate();
            let codes = codes.map(|(index, code)| Code {
                offset: if index < first { 0 } else { after },
                ..code
            });
            target.codes = codes.collect();
        } else if is_reordered {
            // They have both tags of their elements.
            let outer = source.codes.len() - last;
            let outer = source.codes[outer..].iter().find_map(|code| {
                let span = code.span.as_ref()?;
                Some(span.start)
            });
            follow = outer.unwrap_or(usize::MAX);
        }
        if is_misplaced {
            issues.push(MergeIssue {
                unit: unit.id.clone(),
                kind: IssueKind::MisplacedCodes,
            });
        }
        let Self {
            filter,
            original,
            edits,
            ..
        } = self;
        edits.add(
            original,
            unit.span.clone(),
            None,
            (&unit.foreign, follow),
            repeats,
            |output| {
                filter.encode(original, unit, &target, output);
                let written = unit.foreign.len() - output.foreign.len();
                for span in &unit.foreign[written..] {
                    output.copy(span.clone());
                }
            },
        );
    }
}

/// The new value of a property, if it changes.
fn translate_property(
    original: &str,
    property: &Property,
    translations: &Translations,
) -> Option<String> {
    let source = translations.source_language.as_deref()?;
    let target = translations.target_language.as_deref()?;
    if source == target {
        return None;
    }
    let value = &original[property.span.clone()];
    match property.kind {
        PropertyKind::Language => {
            (same_language(value, source) && value != target).then(|| target.to_owned())
        }
        PropertyKind::Direction => {
            let current = value.to_ascii_lowercase().contains("rtl");
            let wanted = is_right_to_left(target);
            let direction = if wanted { "rtl" } else { "ltr" };
            (current != wanted).then(|| format!(" dir=\"{direction}\""))
        }
    }
}

/// A part of [`Written`].
#[derive(Debug, Clone)]
struct Content {
    text: Range<usize>,
    /// The part of [`Written::insertions`] that belongs to it.
    insertions: Range<usize>,
    /// The length with everything inserted.
    size: usize,
}

/// The content of an edit inside another. It is not copied until the end, since edits
/// can be nested as deeply as the document wants.
struct Insertion {
    at: usize,
    content: Content,
}

struct Edit {
    span: Range<usize>,
    content: Content,
}

#[derive(Default)]
struct Written {
    text: String,
    insertions: Vec<Insertion>,
    /// Which parts of `text` are of the original.
    copies: Vec<Copied>,
}

struct Copied {
    /// Where it begins in [`Written::text`].
    at: usize,
    /// Where it is in the original.
    span: Range<usize>,
}

impl Written {
    fn end(&self) -> (usize, usize) {
        (self.text.len(), self.insertions.len())
    }

    /// What was written since `start`, an earlier [`Written::end`].
    fn since(&self, start: (usize, usize)) -> Content {
        let end = self.end();
        let inserted = self.insertions[start.1..].iter();
        Content {
            text: start.0..end.0,
            insertions: start.1..end.1,
            size: inserted.fold(end.0 - start.0, |size, insertion| {
                size.saturating_add(insertion.content.size)
            }),
        }
    }

    /// The whole original with these edits.
    fn edited(&mut self, original: &str, edits: &[Edit]) -> String {
        let start = self.end();
        let whole = 0..original.len();
        self.copy_edited(original, edits, whole, &mut HashMap::new());
        let content = self.since(start);
        let edited = self.assemble(content, original.len());
        self.truncate(start);
        edited
    }

    /// Appends a part of the original with the edits inside it applied. `owners` says
    /// which part an empty edit between two parts belongs to: the first that is written.
    fn copy_edited(
        &mut self,
        original: &str,
        edits: &[Edit],
        span: Range<usize>,
        owners: &mut HashMap<usize, Range<usize>>,
    ) {
        let first = edits.partition_point(|edit| edit.span.start < span.start);
        let mut copied = span.start;
        for edit in edits[first..]
            .iter()
            .take_while(|edit| edit.span.end <= span.end)
        {
            let place = edit.span.start;
            if edit.span.is_empty() && (place == span.start || place == span.end) {
                let owner = owners.entry(place).or_insert_with(|| span.clone());
                if *owner != span {
                    continue;
                }
            }
            self.copy(original, copied..place);
            self.insertions.push(Insertion {
                at: self.text.len(),
                content: edit.content.clone(),
            });
            copied = edit.span.end;
        }
        self.copy(original, copied..span.end);
    }

    fn copy(&mut self, original: &str, span: Range<usize>) {
        if !span.is_empty() {
            let at = self.text.len();
            self.text.push_str(&original[span.clone()]);
            self.copies.push(Copied { at, span });
        }
    }

    /// Forgets what was written since `start`.
    fn truncate(&mut self, start: (usize, usize)) {
        self.text.truncate(start.0);
        self.insertions.truncate(start.1);
        while self.copies.pop_if(|copy| copy.at >= start.0).is_some() {}
    }

    /// The text of `content` with everything inserted.
    fn assemble(&self, content: Content, capacity: usize) -> String {
        let mut output = String::with_capacity(capacity);
        self.walk(content, |span| output.push_str(&self.text[span]));
        output
    }

    /// The same, but says which parts are of the original.
    fn parts(&self, content: Content) -> Vec<ReplacementPart> {
        let mut parts = Vec::new();
        self.walk(content, |span| {
            let mut start = span.start;
            let first = self.copies.partition_point(|copy| copy.at < start);
            let copies = self.copies[first..].iter();
            for copy in copies.take_while(|copy| copy.at < span.end) {
                push_part(
                    &mut parts,
                    ReplacementPart::Text(self.text[start..copy.at].into()),
                );
                push_part(&mut parts, ReplacementPart::Copy(copy.span.clone()));
                start = copy.at + copy.span.len();
            }
            push_part(
                &mut parts,
                ReplacementPart::Text(self.text[start..span.end].into()),
            );
        });
        parts
    }

    /// Calls `each` with every part of the text of `content`, in order.
    fn walk(&self, content: Content, mut each: impl FnMut(Range<usize>)) {
        let mut open = vec![content];
        while let Some(content) = open.last_mut() {
            match content.insertions.next() {
                Some(index) => {
                    let insertion = &self.insertions[index];
                    each(content.text.start..insertion.at);
                    content.text.start = insertion.at;
                    open.push(insertion.content.clone());
                }
                None => {
                    each(content.text.clone());
                    open.pop();
                }
            }
        }
    }
}

/// Appends `part` to `parts`, as a part of the last one if possible.
fn push_part(parts: &mut Vec<ReplacementPart>, part: ReplacementPart) {
    match (parts.last_mut(), part) {
        (_, ReplacementPart::Text(text)) if text.is_empty() => {}
        (Some(ReplacementPart::Text(last)), ReplacementPart::Text(text)) => last.push_str(&text),
        (Some(ReplacementPart::Copy(last)), ReplacementPart::Copy(span))
            if last.end == span.start =>
        {
            last.end = span.end;
        }
        (_, part) => parts.push(part),
    }
}

/// Where a filter writes the translation of a text unit.
pub struct Output<'e> {
    original: &'e str,
    /// The edits inside the unit.
    inside: &'e [Edit],
    written: &'e mut Written,
    /// Parts of the original that are neither text nor code, and are written before the
    /// first code that comes after them.
    foreign: &'e [Range<usize>],
    /// Where the first code begins that can come after them.
    follow: usize,
    owners: HashMap<usize, Range<usize>>,
    /// The codes written so far, if the translation repeats any.
    seen: Option<HashSet<Range<usize>>>,
    repeated: &'e mut usize,
    max_repeated: usize,
}

impl Output<'_> {
    pub fn push(&mut self, c: char) {
        self.written.text.push(c);
    }

    pub fn push_str(&mut self, text: &str) {
        self.written.text.push_str(text);
    }

    /// Writes a code as it is in the document, apart from translations inside it.
    pub fn push_code(&mut self, code: &Code<'_>) {
        match &code.span {
            Some(span) => {
                while span.start >= self.follow
                    && let Some((next, rest)) = self.foreign.split_first()
                    && next.end <= span.start
                {
                    self.copy(next.clone());
                    self.foreign = rest;
                }
                self.push_span(span.clone());
            }
            None => self.push_str(&code.data),
        }
    }

    /// Writes a part of the document, apart from translations inside it.
    pub fn push_span(&mut self, span: Range<usize>) {
        let repeats = self
            .seen
            .as_mut()
            .is_some_and(|seen| !seen.insert(span.clone()));
        if repeats && *self.repeated > self.max_repeated {
            return;
        }
        let start = self.written.end();
        self.copy(span.clone());
        if repeats {
            let size = self.written.since(start).size;
            *self.repeated = self.repeated.saturating_add(size);
        }
    }

    fn copy(&mut self, span: Range<usize>) {
        self.written
            .copy_edited(self.original, self.inside, span, &mut self.owners);
    }

    /// Writes a code after `change` has changed how it is written.
    pub fn push_code_as(&mut self, code: &Code<'_>, change: impl FnOnce(&str) -> String) {
        let start = self.written.end();
        self.push_code(code);
        if *self.repeated > self.max_repeated {
            return;
        }
        let content = self.written.since(start);
        let text = self.written.assemble(content, 0);
        let changed = change(&text);
        if changed != text {
            self.written.truncate(start);
            self.push_str(&changed);
        }
    }
}

/// Replacements in a document. One can be inside another, but no two overlap otherwise.
pub struct Edits {
    written: Written,
    /// By start and end. A tree, as the edits of a document can come in any order.
    list: BTreeMap<(usize, usize), Content>,
    /// The size of what repeated codes wrote again.
    repeated: usize,
    /// The same, as far as it is known before anything is written.
    planned: usize,
    max_repeated: usize,
}

impl Edits {
    /// For changes to `original`.
    pub fn new(original: &str) -> Self {
        let max_repeated = MAX_REPEATED.max(original.len().saturating_mul(10));
        Self {
            written: Written::default(),
            list: BTreeMap::new(),
            repeated: 0,
            planned: 0,
            max_repeated,
        }
    }

    /// Adds an edit. Those inside `span` are part of it from then on, and are written where
    /// it copies the original. An edit inside another one that is there already does nothing.
    /// `repeats` says whether it copies anything more than once.
    pub fn replace(
        &mut self,
        original: &str,
        span: Range<usize>,
        repeats: bool,
        write: impl FnOnce(&mut Output<'_>),
    ) {
        self.add(original, span, None, (&[], 0), repeats, write);
    }

    /// Adds an edit that takes `moved`, a later part of the document, with it. That goes
    /// from its place, and the edits in it are written where this one copies it.
    pub fn replace_with(
        &mut self,
        original: &str,
        span: Range<usize>,
        moved: Option<Range<usize>>,
        repeats: bool,
        write: impl FnOnce(&mut Output<'_>),
    ) {
        self.add(original, span, moved, (&[], 0), repeats, write);
    }

    fn add(
        &mut self,
        original: &str,
        span: Range<usize>,
        moved: Option<Range<usize>>,
        (foreign, follow): (&[Range<usize>], usize),
        repeats: bool,
        write: impl FnOnce(&mut Output<'_>),
    ) {
        if self.is_replaced(&span) {
            return;
        }
        let mut inside = self.take_inside(&span);
        if let Some(moved) = moved.filter(|moved| !self.is_replaced(moved)) {
            inside.append(&mut self.take_inside(&moved));
            let nothing = self.written.since(self.written.end());
            self.list.insert((moved.start, moved.end), nothing);
        }
        let start = self.written.end();
        write(&mut Output {
            original,
            inside: &inside,
            written: &mut self.written,
            foreign,
            follow,
            owners: HashMap::new(),
            seen: repeats.then(HashSet::new),
            repeated: &mut self.repeated,
            max_repeated: self.max_repeated,
        });
        let content = self.written.since(start);
        self.list.insert((span.start, span.end), content);
    }

    /// Takes the edits inside `span` from the list. Insertions right before and after it are
    /// not part of it.
    fn take_inside(&mut self, span: &Range<usize>) -> Vec<Edit> {
        let first = match span.is_empty() {
            true => (span.start, 0),
            false => (span.start, span.start + 1),
        };
        let inside = self.list.range(first..).map(|(&place, _)| place);
        let inside = inside
            .take_while(|&(start, end)| end <= span.end && (start < span.end || span.is_empty()));
        let inside: Vec<_> = inside.collect();
        let take = |(start, end)| {
            let content = self.list.remove(&(start, end))?;
            let span = start..end;
            Some(Edit { span, content })
        };
        inside.into_iter().filter_map(take).collect()
    }

    /// Whether something larger that `span` is in is replaced.
    fn is_replaced(&self, span: &Range<usize>) -> bool {
        let before = self.list.range(..(span.start, 0)).next_back();
        if before.is_some_and(|(&(_, end), _)| end > span.start) {
            return true;
        }
        let larger = (span.start, span.end + 1)..=(span.start, usize::MAX);
        !span.is_empty() && self.list.range(larger).next().is_some()
    }

    /// Counts what a translation repeats before it is written. Returns false if it is too
    /// much, and then [`Self::apply`] fails.
    pub fn repeat(&mut self, size: usize) -> bool {
        self.planned = self.planned.saturating_add(size);
        self.planned <= self.max_repeated
    }

    /// How much [`Self::repeat`] still allows.
    pub fn room_to_repeat(&self) -> usize {
        self.max_repeated.saturating_sub(self.planned)
    }

    /// Each edit with what it writes, in order.
    fn into_replacements(self) -> Vec<Replacement> {
        let edits = self.list.into_iter();
        edits
            .map(|((start, end), content)| Replacement {
                span: start..end,
                content: self.written.parts(content),
            })
            .collect()
    }

    /// Whether nothing changes.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty() && self.planned <= self.max_repeated
    }

    /// The whole document with the changes.
    pub fn apply(mut self, original: &str) -> Result<String, FilterError> {
        let (merged, _) = self.apply_checked(original, None)?;
        Ok(merged)
    }

    /// Like [`Self::apply`], but leaves out changes that `checker` does not allow. Returns where
    /// they are.
    fn apply_checked(
        &mut self,
        original: &str,
        checker: Option<Checker<'_>>,
    ) -> Result<(String, Vec<Range<usize>>), FilterError> {
        if self.repeated.max(self.planned) > self.max_repeated {
            return Err(FilterError::TooLarge);
        }
        let checker = checker.unwrap_or_else(|| Box::new(|_| true));
        Ok(self.leave_out(original, checker, &mut budget(original)))
    }

    /// Forgets the changes that `checker` does not allow. Returns the document with all others,
    /// and where those are, in order. `budget` is how much to read again in the search for them,
    /// before all changes that could be at fault are left out.
    fn leave_out(
        &mut self,
        original: &str,
        checker: Checker<'_>,
        budget: &mut usize,
    ) -> (String, Vec<Range<usize>>) {
        let mut left_out = Vec::new();
        if self.list.is_empty() {
            return (original.to_owned(), left_out);
        }
        let list = std::mem::take(&mut self.list).into_iter();
        let edits = list.map(|((start, end), content)| Edit {
            span: start..end,
            content,
        });
        let mut edits: Vec<_> = edits.collect();
        let written = &mut self.written;
        let mut merged = written.edited(original, &edits);
        let mut fine = 0;
        while fine < edits.len() && !checker(&merged) {
            // The first edits are fine together, and all of them are not.
            let mut broken = edits.len();
            while fine + 1 < broken && *budget > 0 {
                let middle = fine.midpoint(broken);
                merged = written.edited(original, &edits[..middle]);
                *budget = budget.saturating_sub(merged.len());
                match checker(&merged) {
                    true => fine = middle,
                    false => broken = middle,
                }
            }
            if *budget == 0 {
                left_out.extend(edits.drain(fine..).map(|edit| edit.span));
            } else {
                left_out.push(edits.remove(broken - 1).span);
            }
            merged = written.edited(original, &edits);
            *budget = budget.saturating_sub(merged.len());
        }
        let edits = edits.into_iter();
        self.list = edits
            .map(|Edit { span, content }| ((span.start, span.end), content))
            .collect();
        left_out.sort_unstable_by_key(|span| (span.start, span.end));
        (merged, left_out)
    }
}

/// How much to read again of a document and of those in it, see [`Edits::leave_out`].
fn budget(document: &str) -> usize {
    MAX_CHECKED.max(document.len().saturating_mul(50))
}

/// Which one of some changes, in order and without overlaps, has the one of a unit in it. An
/// empty unit next to a change is not in it, see [`Edits::take_inside`].
fn edit_with(edits: &[Range<usize>], unit: &Range<usize>) -> Option<usize> {
    let first = edits.partition_point(|edit| edit.end < unit.end);
    let near = edits[first..].iter();
    let near = near.take_while(|edit| edit.start <= unit.start);
    let mut near = near.zip(first..);
    let (_, index) = near.find(|&(edit, _)| {
        let is_inside = edit.start < unit.start && unit.start < edit.end;
        edit == unit || !unit.is_empty() || is_inside
    })?;
    Some(index)
}

fn same_content(a: &TextFragment<'_>, b: &TextFragment<'_>) -> bool {
    let place = |code: &Code<'_>| (code.offset, code.id, code.kind);
    a.text == b.text && a.codes.iter().map(place).eq(b.codes.iter().map(place))
}

/// Whether `target` has the [`TextUnit::outer_codes`] where the source has them, and nowhere
/// else.
fn keeps_outer_codes(unit: &TextUnit<'_>, target: &TextFragment<'_>) -> bool {
    let (first, last) = unit.outer_codes;
    if (first, last) == (0, 0) {
        return true;
    }
    let (source, codes) = (&unit.source.codes, &target.codes);
    // Without anything between them, all codes are outside.
    let is_all = first + last > source.len();
    if codes.len() < first.max(last) || (is_all && codes.len() != source.len()) {
        return false;
    }
    let is_same = |a: &[Code<'_>], b: &[Code<'_>]| {
        let spans = a.iter().map(|code| &code.span);
        spans.eq(b.iter().map(|code| &code.span))
    };
    let (before, others) = codes.split_at(first);
    let after = &codes[codes.len() - last..];
    let (source_before, source_after) = (&source[..first], &source[source.len() - last..]);
    if !is_same(before, source_before) || !is_same(after, source_after) {
        return false;
    }
    let place = |code: &Code<'_>| code.span.as_ref().map(|span| span.start);
    let start = source_before.last().and_then(place);
    let end = source_after.first().and_then(place);
    let is_inner = |code: &Code<'_>| {
        let place = place(code);
        place.is_none() || (place > start && (end.is_none() || place < end))
    };
    let is_blank = |text: &str| text.trim_matches([' ', '\t', '\r', '\n']).is_empty();
    let start = before.last().map_or(0, |code| code.offset);
    let end = after.first().map_or(target.text.len(), |code| code.offset);
    let mut inner = others.iter().take(others.len().saturating_sub(last));
    inner.all(is_inner) && is_blank(&target.text[..start]) && is_blank(&target.text[end..])
}

/// Leaves out what `characters` does not allow, and says whether there is nothing of it.
fn with_characters(
    mut text: TextFragment<'_>,
    characters: Option<fn(char) -> bool>,
) -> (TextFragment<'_>, bool) {
    let Some(is_allowed) = characters else {
        return (text, true);
    };
    let mut is_whole = true;
    // The document has the others.
    for code in text.codes.iter_mut().filter(|code| code.span.is_none()) {
        if !code.data.chars().all(is_allowed) {
            is_whole = false;
            code.data = code.data.chars().filter(|&c| is_allowed(c)).collect();
        }
    }
    if text.text.chars().all(is_allowed) {
        return (text, is_whole);
    }
    let mut kept = String::with_capacity(text.text.len());
    let mut start = 0;
    for code in &mut text.codes {
        kept.extend(
            text.text[start..code.offset]
                .chars()
                .filter(|&c| is_allowed(c)),
        );
        start = code.offset;
        code.offset = kept.len();
    }
    kept.extend(text.text[start..].chars().filter(|&c| is_allowed(c)));
    text.text = kept.into();
    (text, false)
}

/// How the elements of a text contain each other.
#[derive(Default)]
struct Nesting {
    /// Whether an element ends outside the one it begins in.
    crosses: bool,
    /// Whether an element lacks a tag that the source has.
    is_incomplete: bool,
    /// The codes with only one tag of an element, and how many others they are in.
    halves: Vec<((u32, CodeKind), usize)>,
    /// Whether there is a code that is not from the document.
    has_unknown: bool,
}

impl Nesting {
    fn of(text: &TextFragment<'_>) -> Self {
        let mut nesting = Self::default();
        let mut excess = HashMap::new();
        for code in text.codes.iter().filter(|code| code.paired) {
            let excess = excess.entry(code.id).or_insert(0i64);
            *excess += if code.kind == CodeKind::Open { 1 } else { -1 };
        }
        excess.retain(|_, excess| *excess != 0);
        nesting.is_incomplete = !excess.is_empty();
        let mut open = Vec::new();
        for code in &text.codes {
            nesting.has_unknown |= code.span.is_none();
            match code.kind {
                CodeKind::Placeholder => {}
                _ if code.paired && excess.contains_key(&code.id) => {}
                CodeKind::Open if code.paired => open.push(code.id),
                CodeKind::Close if code.paired => {
                    nesting.crosses |= open.pop_if(|id| *id == code.id).is_none();
                }
                kind => nesting.halves.push(((code.id, kind), open.len())),
            }
        }
        nesting.crosses |= !open.is_empty();
        nesting
    }

    /// Whether this can be written instead of `source` without breaking elements.
    fn replaces(&self, source: &Self) -> bool {
        !self.crosses && !self.is_incomplete && !self.has_unknown && self.halves == source.halves
    }

    /// Whether this is like `source`, apart from codes that are lost or repeated. Those are
    /// reported as such.
    fn resembles(&self, source: &Self) -> bool {
        let mut seen = HashSet::new();
        let halves = self.halves.iter().filter(|(half, _)| seen.insert(*half));
        let halves: Vec<_> = halves.collect();
        let kept = source.halves.iter().filter(|(half, _)| seen.contains(half));
        (source.crosses || !self.crosses) && kept.eq(halves)
    }
}

/// Takes the content of each code from the original, since tools may alter it. Says
/// as well whether the target repeats any.
fn restore_codes<'t>(
    unit: &'t TextUnit<'_>,
    target: &'t TextFragment<'static>,
    issues: &mut Vec<MergeIssue>,
) -> (TextFragment<'t>, bool) {
    // The two ends of a pair have the same number.
    let mut reported = HashSet::new();
    let mut report = |kind: IssueKind| {
        if reported.insert(kind.clone()) {
            let unit = unit.id.clone();
            issues.push(MergeIssue { unit, kind });
        }
    };
    if target.is_empty() && !unit.source.is_empty() {
        report(IssueKind::EmptyTarget);
    }
    let mut uses = vec![0u32; unit.source.codes.len()];
    let mut known = HashMap::with_capacity(unit.source.codes.len());
    for (index, code) in unit.source.codes.iter().enumerate() {
        known.entry((code.id, code.kind)).or_insert(index);
    }
    let codes = target
        .codes
        .iter()
        .map(|code| {
            let mut restored = match known.get(&(code.id, code.kind)) {
                Some(&index) => {
                    uses[index] += 1;
                    if uses[index] == 2 {
                        report(IssueKind::RepeatedCode(code.id.to_string()));
                    }
                    unit.source.codes[index].borrowed()
                }
                None => {
                    report(IssueKind::UnknownCode(code.id.to_string()));
                    code.borrowed()
                }
            };
            restored.offset = code.offset;
            restored
        })
        .collect();
    for (code, _) in unit
        .source
        .codes
        .iter()
        .zip(&uses)
        .filter(|(_, uses)| **uses == 0)
    {
        report(IssueKind::MissingCode(code.id.to_string()));
    }
    let text = target.text.as_ref().into();
    let repeats = uses.iter().any(|&uses| uses > 1);
    (TextFragment { text, codes }, repeats)
}
