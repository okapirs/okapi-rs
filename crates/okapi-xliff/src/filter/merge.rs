//! Puts translations into the targets of an XLIFF document.
//!
//! Only what changes is written, and codes are copied from the document. So a document with a
//! structure that nobody asked about keeps it, and it stays well-formed: a translation whose
//! codes would break it gets them after its text.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

use okapi_core::{
    CodeKind, Edits, FilterError, IssueKind, MergeIssue, MergeReport, Output, ResourceId,
    language_tag, same_language,
};

use super::config::XliffConfig;
use super::document::{DocumentReader, Element, File, Item, Target, Unit, has_targets_in};
use super::text::{Code, Container};
use super::write::file_name;
use crate::writer::{Escape, escape};

/// A translated XLIFF file, for [`XliffFilter::merge`](super::XliffFilter::merge).
#[derive(Default)]
pub struct TranslatedXliff<'x> {
    files: Vec<TranslatedFile<'x>>,
    /// The files by name. Several can have the same one.
    by_name: HashMap<String, Vec<usize>>,
}

struct TranslatedFile<'x> {
    target_language: Option<String>,
    /// Several units can have the same id.
    units: HashMap<Cow<'x, str>, Vec<Unit<'x>>>,
}

impl<'x> TranslatedXliff<'x> {
    /// Reads the file that [`XliffFilter::extract`](super::XliffFilter::extract) wrote after its
    /// targets were translated.
    pub fn read(xliff: &'x str) -> Result<Self, FilterError> {
        let config = XliffConfig {
            preserve_whitespace: true,
            ..XliffConfig::default()
        };
        let mut translated = Self::default();
        let mut open = Vec::new();
        let xliff = xliff.strip_prefix('\u{FEFF}').unwrap_or(xliff);
        let reader = DocumentReader::new(xliff, &config).with_ids();
        reader.read(|item| {
            match item {
                Item::StartFile(file) => {
                    let index = translated.files.len();
                    let name = file_name(&file).into_owned();
                    translated.by_name.entry(name).or_default().push(index);
                    translated.files.push(TranslatedFile {
                        target_language: file.target_language.map(|own| language_tag(&own)),
                        units: HashMap::new(),
                    });
                    open.push(index);
                }
                Item::EndFile => {
                    open.pop();
                }
                Item::Unit(mut unit) => {
                    unit.balance();
                    let file = open
                        .last()
                        .and_then(|&index| translated.files.get_mut(index));
                    if let Some(file) = file {
                        file.units.entry(unit.id.clone()).or_default().push(*unit);
                    }
                }
                Item::StartGroup(_) | Item::EndGroup => {}
            }
            Ok(())
        })?;
        Ok(translated)
    }
}

/// A file of the document while it is read.
struct OpenFile<'x> {
    file: File<'x>,
    /// Which one of the translated files it is.
    translated: Option<usize>,
    /// How many units had each id so far.
    units: HashMap<Cow<'x, str>, usize>,
    has_targets: bool,
    is_changed: bool,
}

pub(super) fn merge(
    config: &XliffConfig,
    original: &str,
    translated: &TranslatedXliff<'_>,
) -> Result<(String, MergeReport), FilterError> {
    let mut report = MergeReport::default();
    let mut edits = Edits::new(original);
    let mut open: Vec<OpenFile<'_>> = Vec::new();
    let mut count = 0;
    let mut names: HashMap<String, usize> = HashMap::new();
    DocumentReader::new(original, config).read(|item| {
        match item {
            Item::StartFile(file) => {
                let name = file_name(&file).into_owned();
                let same_name = translated.by_name.get(&name);
                let seen = names.entry(name).or_default();
                let index = same_name.and_then(|files| files.get(*seen).copied());
                // A tool can have changed the names.
                let index = index.or((count < translated.files.len()).then_some(count));
                (*seen, count) = (*seen + 1, count + 1);
                let language = index.and_then(|index| {
                    let file = translated.files.get(index)?;
                    file.target_language.as_deref()
                });
                open.push(OpenFile {
                    has_targets: has_targets_in(&file, language.unwrap_or_default()),
                    file,
                    translated: index,
                    units: HashMap::new(),
                    is_changed: false,
                });
            }
            Item::EndFile => {
                if let Some(file) = open.pop().filter(|file| file.is_changed)
                    && (file.file.target_language.is_none() || !file.has_targets)
                    && let Some(index) = file.translated
                    && let Some(language) = &translated.files[index].target_language
                {
                    let place = file.file.tag;
                    let mut tag = original[place.clone()].to_owned();
                    set_attribute(&mut tag, "target-language", language);
                    edits.replace(original, place, false, |output| output.push_str(&tag));
                }
            }
            Item::Unit(mut unit) => {
                let Some(file) = open.last_mut() else {
                    return Ok(());
                };
                let number = file.units.entry(unit.id.clone()).or_default();
                let translated = file.translated.map(|index| &translated.files[index]);
                let (translation, language) = match translated {
                    Some(translated) => {
                        let units = translated.units.get(unit.id.as_ref());
                        let unit = units.and_then(|units| units.get(*number));
                        (unit, translated.target_language.as_deref())
                    }
                    None => (None, None),
                };
                *number += 1;
                if !unit.is_translatable {
                    return Ok(());
                }
                let merge = UnitMerge {
                    config,
                    original,
                    language,
                    has_targets: file.has_targets,
                };
                let is_changed = merge.unit(&mut unit, translation, &mut edits, &mut report);
                file.is_changed |= is_changed;
            }
            Item::StartGroup(_) | Item::EndGroup => {}
        }
        Ok(())
    })?;
    Ok((edits.apply(original)?, report))
}

/// A piece of a text in an order that can be compared.
#[derive(Debug, PartialEq, Eq)]
enum Piece<'t> {
    Text(Cow<'t, str>),
    Code(Key<'t>),
    Segment(&'t str),
    SegmentEnd,
}

/// What a code is known by in the translated file.
type Key<'t> = (CodeKind, Cow<'t, str>);

/// A code, and the id of the segment that it is in.
type Place<'t> = (Option<&'t str>, Key<'t>);

/// What to write in a target.
enum Part<'t, 'x> {
    Text(Cow<'t, str>),
    Code(&'t Code<'x>),
    Segment(Cow<'t, str>),
    SegmentEnd,
}

struct UnitMerge<'m> {
    config: &'m XliffConfig,
    original: &'m str,
    language: Option<&'m str>,
    /// Whether the targets of the file are in this language.
    has_targets: bool,
}

impl UnitMerge<'_> {
    /// Merges the translation of a unit. Says whether that changes the document.
    fn unit(
        &self,
        unit: &mut Unit<'_>,
        translation: Option<&Unit<'_>>,
        edits: &mut Edits,
        report: &mut MergeReport,
    ) -> bool {
        report.units += 1;
        let has_translation = |unit: &&Unit<'_>| {
            let target = unit.target.as_ref();
            target.is_some_and(|target| !target.content.is_empty() || unit.source.is_empty())
        };
        let Some(translation) = translation.filter(has_translation) else {
            report.untranslated += 1;
            return false;
        };
        let Some(translated) = &translation.target else {
            return false;
        };
        let has_text = |own: &Target<'_>| !own.content.is_empty();
        if translated.content.is_empty() && !unit.target.as_ref().is_some_and(has_text) {
            return false;
        }
        unit.balance();
        let mut issues = Vec::new();
        if own_pieces(&unit.source, false) != pieces(&translation.source, false) {
            issues.push(IssueKind::SourceChanged);
        }
        let own_target = unit.target.as_ref();
        let own_target = own_target.filter(|own| self.has_targets && !own.content.is_empty());
        let extracted = own_target.map_or(&unit.source, |own| &own.content);
        let has_segments = extracted.is_segmented || unit.source.is_segmented;
        if extracted.is_segmented && !segment_ids(extracted).eq(segment_ids(&translated.content)) {
            // It can have lacked some of the source, which are there now.
            let mut of_source = segment_ids(&unit.source);
            let is_completed = unit.source.is_segmented
                && of_source.clone().eq(segment_ids(&translated.content))
                && segment_ids(extracted).all(|id| of_source.any(|other| other == id));
            if !is_completed {
                issues.push(IssueKind::SegmentsChanged);
            }
        }

        let state = |own: &Option<Cow<'_, str>>, new: &Option<Cow<'_, str>>| {
            let new = new.as_ref().filter(|&new| Some(new) != own.as_ref());
            new.map(|new| new.clone().into_owned())
        };
        let new_state = state(
            &own_target.and_then(|own| own.state.clone()),
            &translated.state,
        );
        let mut attributes = Vec::new();
        if !self.config.keep_target_state && !self.config.is_sdl {
            let qualifier = state(
                &own_target.and_then(|own| own.state_qualifier.clone()),
                &translated.state_qualifier,
            );
            attributes.extend(new_state.clone().map(|state| ("state", state)));
            attributes.extend(qualifier.map(|qualifier| ("state-qualifier", qualifier)));
        }

        let new = pieces(&translated.content, has_segments);
        let is_same = own_target.is_some() && own_pieces(extracted, has_segments) == new;
        let content = (!is_same).then(|| {
            let codes = Codes {
                target: own_target.map(|own| &own.content),
                source: &unit.source,
                unchanged: match own_target {
                    Some(own) if has_segments => {
                        unchanged_segments(&own.content, &translated.content)
                    }
                    _ => HashMap::new(),
                },
            };
            codes.restore(new, &mut issues)
        });
        let is_changed = content.is_some() || !attributes.is_empty();
        if is_changed {
            self.write(unit, content.as_ref(), attributes, edits);
        }
        if content.is_some() && self.config.is_sdl {
            let state = new_state.as_deref();
            let state = state.and_then(|state| state.strip_prefix("x-sdl-"));
            if let Some(state) = state.or(self.config.sdl_state.as_deref()) {
                let is_segmented = unit.source.is_segmented;
                let changed = is_segmented.then(|| {
                    changed_segments(own_target.map(|own| &own.content), &translated.content)
                });
                for (id, place) in &unit.places.sdl_segments {
                    if changed
                        .as_ref()
                        .is_none_or(|changed| changed.contains(id.as_str()))
                    {
                        let mut tag = self.original[place.clone()].to_owned();
                        set_attribute(&mut tag, "conf", state);
                        edits.replace(self.original, place.clone(), false, |output| {
                            output.push_str(&tag);
                        });
                    }
                }
            }
        }
        let issues = issues.into_iter().map(|kind| MergeIssue {
            unit: ResourceId::named(unit.id.as_ref()),
            kind,
        });
        report.issues.extend(issues);
        is_changed
    }

    /// Writes a target, or adds one after the source.
    fn write(
        &self,
        unit: &Unit<'_>,
        content: Option<&Restored<'_, '_>>,
        mut attributes: Vec<(&str, String)>,
        edits: &mut Edits,
    ) {
        let original = self.original;
        let repeats = content.is_some_and(|content| content.repeats);
        let target = unit.target.as_ref();
        let Some(place) = target.map(|target| &target.place) else {
            let (Some(source), Some(content)) = (&unit.places.last_source, content) else {
                return;
            };
            let prefix = prefix_at(original, source.tag.start);
            let mut tag = format!("<{prefix}target>");
            if let Some(language) = self.language {
                attributes.insert(0, ("xml:lang", language.to_owned()));
            }
            for (name, value) in &attributes {
                set_attribute(&mut tag, name, value);
            }
            let at = source.end.end;
            edits.replace(original, at..at, repeats, |output| {
                // It gets a line of its own if the source has one.
                let before = &original[..source.tag.start];
                let space = &before[before.trim_ascii_end().len()..];
                if space.contains('\n') {
                    output.push_str(space);
                }
                output.push_str(&tag);
                self.content(unit, content, output);
                output.push_str(&format!("</{prefix}target>"));
            });
            return;
        };
        let raw = &original[place.tag.clone()];
        if let Some(language) = self.language
            && let Some(own) = attribute_value(raw, "xml:lang")
            && !same_language(&raw[own], language)
        {
            attributes.push(("xml:lang", language.to_owned()));
        }
        let mut tag = raw.to_owned();
        for (name, value) in &attributes {
            set_attribute(&mut tag, name, value);
        }
        let Some(content) = content else {
            edits.replace(original, place.tag.clone(), false, |output| {
                output.push_str(&tag);
            });
            return;
        };
        let Element { tag: start, end } = place;
        edits.replace(original, start.start..end.end, repeats, |output| {
            output.push_str(opening(&tag));
            output.push_str(">");
            self.content(unit, content, output);
            output.push_str("</");
            output.push_str(name_at(original, start.start));
            output.push_str(">");
        });
    }

    fn content(&self, unit: &Unit<'_>, content: &Restored<'_, '_>, output: &mut Output<'_>) {
        let original = self.original;
        let mut escaped = String::new();
        // The name of each open segment.
        let mut open = Vec::new();
        // The tags of the segments that the document has.
        let mut segments = HashMap::new();
        let containers = unit.target.iter().map(|target| &target.content);
        for part in containers.chain([&unit.source]).flat_map(|c| &c.parts) {
            if let Some(id) = part.id.as_ref().filter(|_| !part.start.is_empty()) {
                segments.entry(id.as_ref()).or_insert(&part.start);
            }
        }
        let mut unchanged = content.unchanged.clone();
        let mut parts = content.parts.iter();
        while let Some(part) = parts.next() {
            match part {
                Part::Text(text) => {
                    escaped.clear();
                    escape(&mut escaped, text, Escape::Content);
                    output.push_str(&escaped);
                }
                Part::Code(code) if code.span.is_empty() && code.closes.is_none() => {
                    output.push_str(&code.data);
                }
                Part::Code(code) => {
                    let raw = &original[code.span.clone()];
                    // An empty element can have content now.
                    if let Some(at) = code.closes.filter(|&at| is_empty_at(original, at)) {
                        output.push_str("</");
                        output.push_str(name_at(original, at));
                        output.push_str(">");
                    }
                    if code.opens.is_some() && raw.ends_with("/>") {
                        let length = opening(raw).len();
                        output.push_span(code.span.start..code.span.start + length);
                        output.push_str(">");
                    } else if !raw.is_empty() {
                        output.push_span(code.span.clone());
                    }
                }
                Part::Segment(id) if unchanged.contains_key(id.as_ref()) => {
                    output.push_span(unchanged.remove(id.as_ref()).expect("it has it"));
                    parts.find(|part| matches!(part, Part::SegmentEnd));
                }
                Part::Segment(id) => match segments.get(id.as_ref()) {
                    Some(&own) => {
                        output.push_str(opening(&original[own.clone()]));
                        output.push_str(">");
                        open.push(Cow::Borrowed(name_at(original, own.start)));
                    }
                    None => {
                        let place = unit.places.last_source.as_ref();
                        let prefix = place.map_or("", |p| prefix_at(original, p.tag.start));
                        let mut tag = format!("<{prefix}mrk mtype=\"seg\">");
                        set_attribute(&mut tag, "mid", id);
                        output.push_str(&tag);
                        open.push(Cow::Owned(format!("{prefix}mrk")));
                    }
                },
                Part::SegmentEnd => {
                    if let Some(name) = open.pop() {
                        output.push_str("</");
                        output.push_str(&name);
                        output.push_str(">");
                    }
                }
            }
        }
    }
}

/// The codes that a translation can have.
struct Codes<'t, 'x> {
    target: Option<&'t Container<'x>>,
    source: &'t Container<'x>,
    /// See [`Restored::unchanged`].
    unchanged: HashMap<String, Range<usize>>,
}

struct Restored<'t, 'x> {
    parts: Vec<Part<'t, 'x>>,
    /// Whether a code is there more than once.
    repeats: bool,
    /// Where the segments are that can stay as they are, with everything that the translation
    /// does not show.
    unchanged: HashMap<String, Range<usize>>,
}

impl<'t, 'x> Codes<'t, 'x> {
    /// Looks up the codes of a translation.
    fn restore(mut self, pieces: Vec<Piece<'t>>, issues: &mut Vec<IssueKind>) -> Restored<'t, 'x> {
        let mut wanted = HashMap::new();
        let mut segment = None;
        for piece in &pieces {
            match piece {
                Piece::Text(_) => {}
                Piece::Segment(id) => segment = Some(*id),
                Piece::SegmentEnd => segment = None,
                Piece::Code(key) => *wanted.entry((segment, key.clone())).or_default() += 1,
            }
        }
        let mut of_source = Pool::new(self.source, &wanted);
        let mut of_target = self.target.map(|target| Pool::new(target, &wanted));
        let codes = self.target.into_iter().chain([self.source]);
        let marks = codes
            .flat_map(codes_of)
            .filter(|code| code.written_mark().is_some());
        let mark_ends: HashMap<_, _> = marks
            .filter_map(|code| Some((code.closes?, code)))
            .collect();
        let mut reported = HashSet::new();
        let mut report = |kind: IssueKind| {
            if reported.insert(kind.clone()) {
                issues.push(kind);
            }
        };
        let mut uses: HashMap<Key<'_>, usize> = HashMap::new();
        // Marks have no ids, but each ends the one that began last.
        let mut open_marks: Vec<&Code<'_>> = Vec::new();
        let mut parts = Vec::with_capacity(pieces.len());
        let mut repeats = false;
        let mut has_lost = false;
        let mut push_text = |parts: &mut Vec<Part<'t, 'x>>, text: Cow<'t, str>| {
            let text = match text.chars().all(is_xml_character) {
                true => text,
                false => {
                    has_lost = true;
                    text.chars().filter(|&c| is_xml_character(c)).collect()
                }
            };
            match parts.last_mut() {
                // There was a code that nobody knows.
                Some(Part::Text(last)) => last.to_mut().push_str(&text),
                _ => parts.push(Part::Text(text)),
            }
        };
        for piece in pieces {
            match piece {
                Piece::Text(text) => push_text(&mut parts, text),
                Piece::Segment(id) => {
                    segment = Some(id);
                    parts.push(Part::Segment(id.into()));
                }
                Piece::SegmentEnd => {
                    segment = None;
                    parts.push(Part::SegmentEnd);
                }
                Piece::Code(key) => {
                    let place = (segment, key);
                    let key = &place.1;
                    let used = uses.entry(key.clone()).or_default();
                    let added = of_source.take_own(&place);
                    let of_target = of_target.as_mut().filter(|own| own.all.contains_key(key));
                    let (code, all) = match (of_target, of_source.all.get(key)) {
                        (Some(own), all) => {
                            // The target can have lacked one of the source.
                            let is_lacking = all.is_some_and(|all| *used < all.len());
                            let code = own.take(&place).or(added.filter(|_| is_lacking));
                            (code, &own.all[key])
                        }
                        (None, Some(all)) => {
                            let others = of_source.others.get_mut(key);
                            (added.or_else(|| others?.pop_front()), all)
                        }
                        (None, None) => {
                            report(IssueKind::UnknownCode(place.1.1.into_owned()));
                            continue;
                        }
                    };
                    let code = code.unwrap_or_else(|| {
                        repeats = true;
                        report(IssueKind::RepeatedCode(key.1.clone().into_owned()));
                        all[0]
                    });
                    *used += 1;
                    let code = match (code.written_mark(), code.kind) {
                        (Some(_), CodeKind::Open) => {
                            open_marks.push(code);
                            code
                        }
                        (Some(_), _) => {
                            let start = open_marks.pop().and_then(|open| open.opens);
                            let partner = start.and_then(|start| mark_ends.get(&start));
                            partner.copied().unwrap_or(code)
                        }
                        (None, _) => code,
                    };
                    parts.push(Part::Code(code));
                }
            }
        }
        let expected = codes_of(self.target.unwrap_or(self.source));
        let mut counts: HashMap<Key<'_>, usize> = HashMap::new();
        for code in expected.clone() {
            let key = key(code);
            // If the source does not have it, the translation can do without it.
            let is_needed = of_source.all.contains_key(&key);
            let used = uses.get(&key).copied().unwrap_or_default();
            let id = key.1.clone();
            let count = counts.entry(key).or_default();
            *count += 1;
            if is_needed && *count > used {
                report(IssueKind::MissingCode(id.into_owned()));
            }
        }
        if !is_nested(&parts) {
            report(IssueKind::MisplacedCodes);
            repeats = false;
            let mut texts = Vec::with_capacity(parts.len());
            for part in parts {
                match part {
                    Part::Text(text) => push_text(&mut texts, text),
                    Part::Code(_) => {}
                    mark => texts.push(mark),
                }
            }
            parts = texts;
            parts.extend(expected.map(Part::Code));
            self.unchanged.clear();
        }
        if has_lost {
            report(IssueKind::LostCharacters);
        }
        Restored {
            parts,
            repeats,
            unchanged: self.unchanged,
        }
    }
}

/// The codes of a text that its translation has not used yet.
struct Pool<'t, 'x> {
    /// Those of the segments that still have as many of the kind, wherever they are now.
    own: HashMap<Place<'t>, VecDeque<&'t Code<'x>>>,
    /// The other ones, which are used in the order of the text.
    others: HashMap<Key<'t>, VecDeque<&'t Code<'x>>>,
    /// All of them, used or not.
    all: HashMap<Key<'t>, Vec<&'t Code<'x>>>,
}

impl<'t, 'x> Pool<'t, 'x> {
    /// `wanted` says how many codes the translation has at each place.
    fn new(container: &'t Container<'x>, wanted: &HashMap<Place<'t>, usize>) -> Self {
        let places = container.parts.iter().flat_map(|part| {
            let id = part.id.as_deref().filter(|_| container.is_segmented);
            let codes = part.fragment.codes.iter();
            codes.map(move |code| ((id, key(code)), code))
        });
        let mut own: HashMap<_, VecDeque<_>> = HashMap::new();
        let mut all: HashMap<_, Vec<_>> = HashMap::new();
        for (place, code) in places.clone() {
            all.entry(place.1.clone()).or_default().push(code);
            own.entry(place).or_default().push_back(code);
        }
        own.retain(|place, codes| wanted.get(place) == Some(&codes.len()));
        let mut others: HashMap<_, VecDeque<_>> = HashMap::new();
        for (place, code) in places {
            if !own.contains_key(&place) {
                others.entry(place.1).or_default().push_back(code);
            }
        }
        Self { own, others, all }
    }

    fn take(&mut self, place: &Place<'t>) -> Option<&'t Code<'x>> {
        let own = self.take_own(place);
        own.or_else(|| self.others.get_mut(&place.1)?.pop_front())
    }

    fn take_own(&mut self, place: &Place<'t>) -> Option<&'t Code<'x>> {
        self.own.get_mut(place)?.pop_front()
    }
}

fn codes_of<'t, 'x>(container: &'t Container<'x>) -> impl Iterator<Item = &'t Code<'x>> + Clone {
    container.parts.iter().flat_map(|part| &part.fragment.codes)
}

fn key<'t>(code: &'t Code<'_>) -> Key<'t> {
    (code.kind, code.written_id())
}

/// Whether every element that begins ends again, inside the one around it.
fn is_nested(parts: &[Part<'_, '_>]) -> bool {
    // Where each open element begins. Segments have no place.
    let mut open = Vec::new();
    for part in parts {
        match part {
            Part::Text(_) => {}
            Part::Segment(_) => open.push(None),
            Part::SegmentEnd => {
                if open.pop() != Some(None) {
                    return false;
                }
            }
            Part::Code(code) => {
                if code.closes.is_some() && open.pop() != Some(code.closes) {
                    return false;
                }
                if code.opens.is_some() {
                    open.push(code.opens);
                }
            }
        }
    }
    open.is_empty()
}

/// Those of the document, with the characters that the XLIFF cannot have as they are there.
fn own_pieces<'t>(container: &'t Container<'_>, with_segments: bool) -> Vec<Piece<'t>> {
    let mut pieces = pieces(container, with_segments);
    for piece in &mut pieces {
        if let Piece::Text(text) = piece
            && !text.chars().all(is_xml_character)
        {
            *text = text.replace(|c| !is_xml_character(c), "\u{fffd}").into();
        }
    }
    pieces
}

fn pieces<'t>(container: &'t Container<'_>, with_segments: bool) -> Vec<Piece<'t>> {
    let mut pieces: Vec<Piece<'t>> = Vec::new();
    let push = |pieces: &mut Vec<Piece<'t>>, text: &'t str| match pieces.last_mut() {
        _ if text.is_empty() => {}
        Some(Piece::Text(last)) => last.to_mut().push_str(text),
        _ => pieces.push(Piece::Text(text.into())),
    };
    for part in &container.parts {
        let id = part.id.as_ref();
        let id = id.filter(|_| with_segments && container.is_segmented);
        if let Some(id) = id {
            pieces.push(Piece::Segment(id));
        }
        let mut copied = 0;
        let fragment = &part.fragment;
        for code in &fragment.codes {
            push(&mut pieces, &fragment.text[copied..code.offset]);
            copied = code.offset;
            pieces.push(Piece::Code(key(code)));
        }
        push(&mut pieces, &fragment.text[copied..]);
        if id.is_some() {
            pieces.push(Piece::SegmentEnd);
        }
    }
    pieces
}

fn segment_ids<'t>(container: &'t Container<'_>) -> impl Iterator<Item = &'t str> + Clone {
    container.parts.iter().filter_map(|part| part.id.as_deref())
}

/// The segments of a target that the translation does not change, and their places.
fn unchanged_segments(old: &Container<'_>, new: &Container<'_>) -> HashMap<String, Range<usize>> {
    let changed = changed_segments(Some(old), new);
    let segments = old.parts.iter().filter(|part| !part.start.is_empty());
    let segments = segments.filter_map(|part| Some((part.id.as_deref()?, part)));
    // Another one can be in it, which comes before it as it ends first.
    let mut last = 0;
    segments
        .filter(|(_, part)| {
            let is_outside = part.start.start >= last;
            last = last.max(part.start.start);
            is_outside
        })
        .filter(|(id, _)| !changed.contains(id))
        .map(|(id, part)| (id.to_owned(), part.start.start..part.end))
        .collect()
}

/// The ids of the segments that differ.
fn changed_segments<'t>(old: Option<&Container<'_>>, new: &'t Container<'_>) -> HashSet<&'t str> {
    let old: HashMap<_, _> = old.map(segments).into_iter().flatten().collect();
    let new = segments(new).into_iter();
    new.filter(|(id, pieces)| old.get(id) != Some(pieces))
        .map(|(id, _)| id)
        .collect()
}

fn segments<'t>(container: &'t Container<'_>) -> Vec<(&'t str, Vec<Piece<'t>>)> {
    let mut segments = Vec::new();
    let mut current = None;
    for piece in pieces(container, true) {
        match piece {
            Piece::Segment(id) => current = Some((id, Vec::new())),
            Piece::SegmentEnd => segments.extend(current.take()),
            piece => {
                if let Some((_, pieces)) = &mut current {
                    pieces.push(piece);
                }
            }
        }
    }
    segments
}

fn is_xml_character(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{fffd}' | '\u{10000}'..)
}

/// The name of the element that begins at `start`, as it is there.
fn name_at(original: &str, start: usize) -> &str {
    let name = &original[start + 1..];
    let end = name.find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'));
    &name[..end.unwrap_or(name.len())]
}

/// Whether the element that begins at `start` has no end tag.
fn is_empty_at(original: &str, start: usize) -> bool {
    let mut quote = None;
    let bytes = original.as_bytes();
    let end = (start..bytes.len()).find(|&at| match (bytes[at], quote) {
        (b'>', None) => true,
        (byte @ (b'"' | b'\''), None) => {
            quote = Some(byte);
            false
        }
        (byte, open) => {
            quote = open.filter(|&open| open != byte);
            false
        }
    });
    end.is_some_and(|end| bytes[end - 1] == b'/')
}

/// The prefix of the element that begins at `start`, with its colon.
fn prefix_at(original: &str, start: usize) -> &str {
    let name = name_at(original, start);
    &name[..name.find(':').map_or(0, |colon| colon + 1)]
}

/// A start tag up to its end, whether the element is empty or not.
fn opening(tag: &str) -> &str {
    let tag = tag.strip_suffix('>').unwrap_or(tag);
    tag.strip_suffix('/').unwrap_or(tag)
}

/// Where the value of an attribute is in a start tag.
fn attribute_value(tag: &str, name: &str) -> Option<Range<usize>> {
    let mut at = 1 + name_at(tag, 0).len();
    loop {
        let rest = &tag[at..];
        let equals = at + rest.find('=')?;
        let quote = equals + tag[equals..].find(['"', '\''])?;
        let value = quote + 1;
        let end = value + tag[value..].find(char::from(tag.as_bytes()[quote]))?;
        if tag[at..equals].trim_ascii() == name {
            return Some(value..end);
        }
        at = end + 1;
    }
}

/// Changes or adds an attribute of a start tag.
fn set_attribute(tag: &mut String, name: &str, value: &str) {
    let mut escaped = String::from("\"");
    escape(&mut escaped, value, Escape::Attribute);
    escaped.push('"');
    match attribute_value(tag, name) {
        Some(own) => tag.replace_range(own.start - 1..own.end + 1, &escaped),
        None => {
            let end = opening(tag).trim_ascii_end().len();
            tag.insert_str(end, &format!(" {name}={escaped}"));
        }
    }
}
