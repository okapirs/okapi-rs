//! Columns whose texts are translated into other columns.
//!
//! The cells of a target column get what is in the source column. That happens in the XML of the
//! worksheet before anything else is read from it, so all that comes later finds the texts where
//! their translations go. If the options join the columns, a text that is in the target column
//! already stays there and is the translation so far.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use okapi_core::{
    IssueKind, MergeIssue, MergeReport, TextFragment, TextUnit, TranslatedUnit, Translations,
};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::document::malformed;
use crate::excel::{MAX_TEXT, too_much_text};
use crate::merge::escape_text;
use crate::package::PackageError;
use crate::ranges::{Area, CellReference};
use crate::shared_formulas::{ParsedFormula, SheetNames};
use crate::worksheet::{CellText, characters, value_of};
use crate::xml::{XmlError, attribute, attribute_at};

/// What the options say about target columns.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct TargetRules {
    /// Whether texts in target columns are translations.
    pub are_joined: bool,
    /// Whether cells of target columns keep their formats.
    pub keep_formats: bool,
    /// Whether the format of the source says if a text is left out.
    pub use_source_formats: bool,
    /// Whether each cell has a unit of its own. Otherwise there is nothing to join.
    pub has_units: bool,
}

/// What is known about a cell in a source or target column.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KnownCell {
    pub text: CellText,
    /// Whether it is left out because of its place, and because of its format.
    pub is_left_out: bool,
    pub is_left_out_by_format: bool,
    /// Whether something has its text as a name.
    pub is_name: bool,
}

/// A worksheet with the pairs of its columns.
pub(crate) struct Pairs<'a> {
    pub part: &'a str,
    pub names: SheetNames<'a>,
    pub xml: &'a str,
    /// The source and the target columns.
    pub columns: &'a [(u32, u32)],
    pub rules: TargetRules,
    pub cells: HashMap<CellReference, KnownCell>,
    /// Whether a cell that is not there yet would be left out.
    pub is_left_out: &'a dyn Fn(CellReference) -> bool,
    /// Whether an empty cell that is not there yet counts for the groups of rows, with this
    /// first cell of its row. That matters only for the XLIFF.
    pub gives_group: &'a dyn Fn(CellReference) -> bool,
}

/// What became of the target columns.
#[derive(Debug, Default)]
pub(crate) struct Targets {
    /// The new XML of the worksheet, if any of them changed.
    pub xml: Option<String>,
    /// The cells whose text stays, but that count as if they were not there.
    pub ignored: HashSet<CellReference>,
    /// The cells that have no unit, and those that have one whatever their format is.
    pub without_unit: HashSet<CellReference>,
    pub with_unit: HashSet<CellReference>,
    /// The cells whose text is the translation of that in another one.
    pub joined: HashMap<CellReference, CellReference>,
    /// The names that others took the place of.
    pub names: Vec<ReplacedName>,
    /// Whether other cells have formulas now.
    pub has_other_formulas: bool,
}

/// A cell whose text was a name.
#[derive(Debug, Clone)]
pub(crate) struct ReplacedName {
    pub place: CellReference,
    pub old: String,
    pub new: String,
}

/// What a cell has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Content {
    Nothing,
    EmptyText,
    Text,
    Other,
}

/// A formula in a cell.
#[derive(Debug, Clone)]
struct Formula {
    span: Range<usize>,
    content: Range<usize>,
    /// Whether it is for this cell alone.
    is_own: bool,
    /// The cells that share it, and whether this one is the first of them.
    group: Option<String>,
    is_first: bool,
    /// What they share, as far as it is known.
    shared: Option<Rc<Shared>>,
}

/// A formula for several cells, which is in the first one of them.
#[derive(Debug)]
struct Shared {
    formula: Option<ParsedFormula>,
    /// Whether that cell has another content now.
    is_lost: std::cell::Cell<bool>,
}

/// A cell in the XML.
#[derive(Debug, Clone)]
struct Cell {
    place: CellReference,
    has_place: bool,
    span: Range<usize>,
    /// Where the name of the element ends.
    name_end: usize,
    content: Range<usize>,
    formula: Option<Formula>,
}

/// A row, or the part of it with its start tag.
#[derive(Default)]
struct Row {
    start: usize,
    cells: Vec<Cell>,
}

type Edit = (Range<usize>, String);

/// Reads the string of a cell.
type ReadText<'f> = dyn FnMut(CellText) -> Result<Option<Rc<str>>, PackageError> + 'f;

impl Pairs<'_> {
    /// Gives the cells in the target columns their content.
    pub fn align(&self, read: &mut ReadText<'_>) -> Result<Targets, PackageError> {
        let mut writer = Writer {
            pairs: self,
            read,
            targets: Targets::default(),
            edits: Vec::new(),
            size: 0,
            added: None,
        };
        // The formulas that depend on that of another cell.
        let mut dependent: Vec<(CellReference, usize, Formula)> = Vec::new();
        let mut all_shared: HashMap<String, Rc<Shared>> = HashMap::new();
        let mut result = Ok(());
        let dimension = rows(self.xml, &mut |mut row| {
            for cell in &mut row.cells {
                let place = cell.place;
                let Some(formula) = &mut cell.formula else {
                    continue;
                };
                let Some(group) = &formula.group else {
                    continue;
                };
                if formula.is_first {
                    let shared = Shared {
                        formula: formula.parse(self.xml, place, self.names)?,
                        is_lost: false.into(),
                    };
                    all_shared.insert(group.clone(), Rc::new(shared));
                }
                formula.shared = all_shared.get(group).cloned();
                if !formula.is_first {
                    dependent.push((place, cell.span.start, formula.clone()));
                }
            }
            if result.is_ok() {
                result = writer.row(&row);
            }
            Ok(())
        });
        let fail = |error| malformed(self.part, self.xml, error);
        let dimension = dimension.map_err(fail)?;
        result?;
        let Writer {
            mut targets,
            mut edits,
            mut size,
            added,
            ..
        } = writer;
        let mut replaced: Option<HashSet<usize>> = None;
        // The others get a formula of their own.
        for (place, start, formula) in dependent {
            let shared = formula.group.and_then(|group| all_shared.get(&group));
            let Some(shared) = formula.shared.as_ref().or(shared) else {
                continue;
            };
            if !shared.is_lost.get() {
                continue;
            }
            // If it is not known, the value stays.
            let new = shared.formula.as_ref().map(|shared| {
                let prefix = prefix(self.xml, formula.span.start);
                let formula = shared.at(place);
                format!("<{prefix}f>{}</{prefix}f>", escape_text(&formula))
            });
            if new.is_none() {
                // Without a formula, the result would be a text to translate.
                let replaced = replaced.get_or_insert_with(|| {
                    let cells = edits.iter().filter(|(span, _)| !span.is_empty());
                    cells.map(|(span, _)| span.start).collect()
                });
                let kind = attribute_at(self.xml, start, "t").map_err(fail)?;
                let is_text = kind.is_some_and(|(_, kind)| kind == "str");
                if is_text && !replaced.contains(&start) {
                    targets.ignored.insert(place);
                }
            }
            let new = new.unwrap_or_default();
            size += new.len();
            if size > MAX_TEXT {
                return Err(too_much_text(self.part));
            }
            edits.push((formula.span, new));
        }
        if let (Some(dimension), Some(added)) = (dimension, added) {
            edits.extend(extend_dimension(self.xml, dimension, added).map_err(fail)?);
        }
        targets.xml = (!edits.is_empty()).then(|| apply(self.xml, edits));
        Ok(targets)
    }
}

/// What a merge does with a unit that has the text of one cell as the translation of another
/// one: the unit for the cell with the translation alone, and its translation. The codes of the
/// translation come after the number `last`. The problems
/// between the texts go into `report`. Returns nothing if there is no translation, which is
/// counted there.
pub(crate) fn split_joined<'t>(
    unit: &TextUnit<'t>,
    last: u32,
    translations: &Translations,
    report: &mut MergeReport,
) -> Option<(TextUnit<'t>, TranslatedUnit)> {
    let own = unit.target.as_ref()?;
    let translated = translations.units.get(&unit.id.to_string());
    let translated = translated.and_then(|unit| unit.target.clone());
    let mut checked = MergeReport::default();
    translations.target_of(unit, &mut checked);
    let Some(target) = translated else {
        report.units += 1;
        report.untranslated += 1;
        return None;
    };
    let mut issue = |kind| {
        let unit = unit.id.clone();
        report.issues.push(MergeIssue { unit, kind });
    };
    let is_changed = |issue: &MergeIssue| issue.kind == IssueKind::SourceChanged;
    if checked.issues.iter().any(is_changed) {
        issue(IssueKind::SourceChanged);
    }
    let without = |text: &TextFragment<'t>| {
        let mut text = text.clone();
        let codes = text.codes.iter_mut();
        codes.for_each(|code| code.id = code.id.saturating_sub(last));
        text
    };
    let own = without(own);
    let mut target = target;
    target.codes.retain_mut(|code| {
        let is_own = code.id > last;
        match is_own {
            true => code.id -= last,
            // The formatting of the source is not in this cell.
            false => issue(IssueKind::UnknownCode(code.id.to_string())),
        }
        is_own
    });
    let translated = TranslatedUnit {
        source: own.clone().into_owned(),
        target: Some(target),
    };
    let own = TextUnit {
        source: own,
        target: None,
        ..unit.clone()
    };
    Some((own, translated))
}

/// Changes the texts of cells in the XML of a worksheet.
pub(crate) fn set_texts(
    xml: &str,
    texts: &HashMap<CellReference, String>,
) -> Result<String, XmlError> {
    let mut edits = Vec::new();
    rows(xml, &mut |row| {
        for cell in &row.cells {
            if let Some(text) = texts.get(&cell.place) {
                let format = attribute_at(xml, cell.span.start, "s")?;
                let format = format.map(|(span, _)| &xml[span]);
                edits.push((
                    cell.span.clone(),
                    with_text(xml, cell, cell.place, format, text),
                ));
            }
        }
        Ok(())
    })?;
    Ok(apply(xml, edits))
}

/// Writes the edits, of which one inside another does nothing.
fn apply(xml: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by_key(|(span, _)| (span.start, span.end));
    let added: usize = edits.iter().map(|(_, new)| new.len()).sum();
    let mut output = String::with_capacity(xml.len() + added);
    let mut copied = 0;
    for (span, new) in edits {
        if span.start >= copied {
            output.push_str(&xml[copied..span.start]);
            output.push_str(&new);
            copied = span.end;
        }
    }
    output.push_str(&xml[copied..]);
    output
}

struct Writer<'p, 'a, 'f> {
    pairs: &'p Pairs<'a>,
    read: &'p mut ReadText<'f>,
    targets: Targets,
    edits: Vec<Edit>,
    /// How much there is in new cells.
    size: usize,
    /// The area of the cells that were not there.
    added: Option<Area>,
}

impl Writer<'_, '_, '_> {
    fn row(&mut self, row: &Row) -> Result<(), PackageError> {
        // Of two cells with the same place, the last one counts.
        let cells = row.cells.iter().map(|cell| (cell.place.column, cell));
        let cells: HashMap<u32, &Cell> = cells.collect();
        let before = self.edits.len();
        let mut new = Vec::new();
        let first = row.cells.iter().map(|cell| cell.place);
        let first = first.min_by_key(|place| place.column);
        for &(source, target) in self.pairs.columns {
            let [source, own] = [source, target].map(|column| cells.get(&column).copied());
            let Some(any) = source.or(own) else {
                continue;
            };
            let place = CellReference {
                row: any.place.row,
                column: target,
            };
            match (
                self.target((place, first.unwrap_or(place)), source, own)?,
                own,
            ) {
                (Some(cell), Some(own)) => {
                    self.lose_formula(own);
                    self.edits.push((own.span.clone(), cell));
                }
                (Some(cell), None) => new.push((place, cell)),
                (None, _) => {}
            }
        }
        let xml = self.pairs.xml;
        let fail = |error| malformed(self.pairs.part, xml, error);
        new.sort_by_key(|(place, _)| place.column);
        if let (Some((first, _)), Some((last, _))) = (new.first(), new.last()) {
            let (first, last) = (*first, *last);
            let spans = attribute_at(xml, row.start, "spans").map_err(fail)?;
            if let Some((span, spans)) = spans
                && let Some(spans) = extend_spans(&spans, first.column, last.column)
            {
                self.edits.push((span, spans));
            }
            let area = self.added.get_or_insert(Area { first, last });
            area.first.row = area.first.row.min(first.row);
            area.first.column = area.first.column.min(first.column);
            area.last.row = area.last.row.max(last.row);
            area.last.column = area.last.column.max(last.column);
        }
        let mut cells = row.cells.iter().peekable();
        for (place, cell) in new {
            // The new cells are in their order, so what comes before one does for the next too.
            while cells
                .next_if(|cell| cell.place.column <= place.column)
                .is_some()
            {}
            let last = row.cells.last();
            let at = cells.peek().map(|next| next.span.start);
            let at = at.or(last.map(|last| last.span.end)).unwrap_or_default();
            self.edits.push((at..at, cell));
        }
        if self.edits.len() > before {
            // Cells without a place are where the one before says.
            for cell in row.cells.iter().filter(|cell| !cell.has_place) {
                let at = cell.name_end;
                self.edits.push((at..at, format!(" r=\"{}\"", cell.place)));
            }
        }
        Ok(())
    }

    /// The new XML of the cell at `place`, which is nothing at all if it is removed. `source` is
    /// the cell with its text, and `own` what is there now. `first` is the first cell of the row.
    fn target(
        &mut self,
        (place, first): (CellReference, CellReference),
        source: Option<&Cell>,
        own: Option<&Cell>,
    ) -> Result<Option<String>, PackageError> {
        let Pairs {
            part, xml, cells, ..
        } = self.pairs;
        let rules = self.pairs.rules;
        let fail = |error| malformed(part, xml, error);
        let known = |cell: Option<&Cell>| cell.and_then(|cell| cells.get(&cell.place)).copied();
        let (known_source, known_own) = (known(source), known(own));
        let is_left_out = match known_own {
            Some(own) => own.is_left_out,
            None => (self.pairs.is_left_out)(place),
        };
        let is_new = own.is_none();
        if is_left_out && !(is_new && rules.are_joined) {
            return Ok(None);
        }
        let by_format = |cell: Option<KnownCell>| cell.is_some_and(|c| c.is_left_out_by_format);
        // With its own format, a cell of a target column can be left out like all others.
        let can_change = !by_format(known_own) || (rules.keep_formats && rules.use_source_formats);
        let counts_source = rules.use_source_formats || !rules.keep_formats;
        if rules.are_joined {
            if source.is_none() && !rules.keep_formats {
                // Okapi removes the text here, but nobody can see that.
                self.targets.ignored.insert(place);
                return Ok(None);
            }
            let content = self.content(own, known_own)?;
            let of_source = self.content(source, known_source)?;
            if content == Content::Other {
                return Ok(None);
            }
            if content == Content::Text {
                match (source, of_source) {
                    (Some(source), Content::EmptyText | Content::Text) if rules.has_units => {
                        if rules.use_source_formats {
                            match by_format(known_source) {
                                true => self.targets.without_unit.insert(place),
                                false => self.targets.with_unit.insert(place),
                            };
                        }
                        self.targets.joined.insert(place, source.place);
                    }
                    _ => {}
                }
                return Ok(None);
            }
            let (Some(source), Some(known)) = (source, known_source) else {
                return Ok(None);
            };
            let is_wanted = !(counts_source && by_format(known_source));
            if !rules.has_units || !can_change {
                return Ok(None);
            }
            if is_left_out || of_source != Content::Text || !is_wanted {
                if !(self.pairs.gives_group)(first) {
                    return Ok(None);
                }
                // Okapi has an empty string there.
                let has_value = match known.text {
                    CellText::Missing => false,
                    CellText::Value(at) => value_of(xml, at).map_err(fail)?.is_some(),
                    _ => true,
                };
                return Ok(Some(empty_string(xml, source, place, has_value)));
            }
            let text = (self.read)(known.text)?.unwrap_or_default();
            if rules.keep_formats && rules.use_source_formats {
                self.targets.with_unit.insert(place);
            }
            let format = format_of(
                xml,
                if rules.keep_formats {
                    own
                } else {
                    Some(source)
                },
            );
            let format = format.map_err(fail)?;
            return self.sized(with_text(xml, source, place, format, &text));
        }

        if !can_change {
            return Ok(None);
        }
        let is_name = known_own.is_some_and(|own| own.is_name);
        let Some(source) = source else {
            if rules.keep_formats {
                return Ok(None);
            }
            if is_name && self.content(own, known_own)? == Content::Text {
                self.targets.without_unit.insert(place);
                return Ok(None);
            }
            return Ok(Some(String::new()));
        };
        if rules.keep_formats && rules.use_source_formats {
            if by_format(known_source) {
                self.targets.without_unit.insert(place);
                return Ok(None);
            }
            self.targets.with_unit.insert(place);
        }
        if is_name && self.content(own, known_own)? == Content::Text {
            if self.content(Some(source), known_source)? != Content::Text {
                self.targets.without_unit.insert(place);
                return Ok(None);
            }
            let mut text = |cell: Option<KnownCell>| match cell {
                Some(cell) => Ok((self.read)(cell.text)?.unwrap_or_default()),
                None => Ok::<_, PackageError>(Rc::default()),
            };
            let (old, new) = (
                text(known_own)?.to_string(),
                text(known_source)?.to_string(),
            );
            self.targets.names.push(ReplacedName { place, old, new });
        }
        let format = format_of(
            xml,
            if rules.keep_formats {
                own
            } else {
                Some(source)
            },
        );
        let format = format.map_err(fail)?;
        let refers_to_place = match &source.formula {
            Some(formula) => {
                let refers = formula.refers_to(xml, source.place, place, self.pairs.names);
                refers.map_err(fail)?
            }
            None => false,
        };
        if refers_to_place {
            // Only its result goes there, which is no text to translate, as with the formula.
            self.targets.ignored.insert(place);
        }
        let cell = copy(xml, source, place, format, refers_to_place).map_err(fail)?;
        self.targets.has_other_formulas |= source.formula.is_some();
        self.sized(cell)
    }

    fn sized(&mut self, cell: String) -> Result<Option<String>, PackageError> {
        self.size += cell.len();
        match self.size > MAX_TEXT {
            true => Err(too_much_text(self.pairs.part)),
            false => Ok(Some(cell)),
        }
    }

    fn content(
        &mut self,
        cell: Option<&Cell>,
        known: Option<KnownCell>,
    ) -> Result<Content, PackageError> {
        let (Some(cell), Some(known)) = (cell, known) else {
            return Ok(Content::Nothing);
        };
        Ok(match known.text {
            CellText::Missing => Content::Nothing,
            CellText::Value(_) if cell.formula.is_some() => Content::Other,
            CellText::Value(at) => {
                let value = value_of(self.pairs.xml, at);
                let fail = |error| malformed(self.pairs.part, self.pairs.xml, error);
                match value.map_err(fail)? {
                    Some((_, value)) if !value.is_empty() => Content::Other,
                    _ => Content::Nothing,
                }
            }
            text => match (self.read)(text)? {
                Some(text) if text.is_empty() => Content::EmptyText,
                Some(_) => Content::Text,
                None => Content::Nothing,
            },
        })
    }

    fn lose_formula(&mut self, cell: &Cell) {
        if let Some(formula) = &cell.formula {
            self.targets.has_other_formulas = true;
            if let Some(shared) = formula.shared.as_ref().filter(|_| formula.is_first) {
                shared.is_lost.set(true);
            }
        }
    }
}

/// The number of the format of a cell, as it is in the XML.
fn format_of<'x>(xml: &'x str, cell: Option<&Cell>) -> Result<Option<&'x str>, XmlError> {
    let Some(cell) = cell else {
        return Ok(None);
    };
    let format = attribute_at(xml, cell.span.start, "s")?;
    Ok(format.map(|(span, _)| &xml[span]))
}

/// A cell for `place` with the content of another one, whose formula can need this place.
fn copy(
    xml: &str,
    cell: &Cell,
    place: CellReference,
    format: Option<&str>,
    refers_to_place: bool,
) -> Result<String, XmlError> {
    let formula = cell.formula.as_ref();
    // The results of these can be in several cells. What they are in this one, a reference says.
    let is_reference = formula.is_some_and(|formula| !formula.is_own);
    let formula = formula.filter(|_| is_reference || refers_to_place);
    let mut new = start_tag(xml, cell, place, format);
    let tag = Reader::from_str(&xml[cell.span.start..]).read_event();
    if let Ok(Event::Start(tag) | Event::Empty(tag)) = tag {
        for attribute in tag.attributes().with_checks(false) {
            let attribute = attribute.map_err(|error| (cell.span.start, error.to_string()))?;
            let name = attribute.key.as_ref();
            let is_left_out = match name {
                b"r" | b"s" => true,
                // This is about a formula with several results.
                b"cm" => is_reference,
                _ => false,
            };
            if !is_left_out {
                // The parser returns slices of the tag.
                let start = name.as_ptr() as usize - xml.as_ptr() as usize;
                let value = attribute.value.as_ptr() as usize - xml.as_ptr() as usize;
                new.push(' ');
                new.push_str(&xml[start..value + attribute.value.len() + 1]);
            }
        }
    }
    if cell.content.is_empty() {
        new.push_str("/>");
        return Ok(new);
    }
    new.push('>');
    match formula {
        Some(Formula { span, .. }) => {
            new.push_str(&xml[cell.content.start..span.start]);
            // No cell can be computed from itself, so only the value can be there.
            if !refers_to_place {
                let prefix = prefix(xml, cell.span.start);
                new.push_str(&format!("<{prefix}f>{}</{prefix}f>", cell.place));
            }
            new.push_str(&xml[span.end..cell.span.end]);
        }
        None => new.push_str(&xml[cell.content.start..cell.span.end]),
    }
    Ok(new)
}

/// A cell for `place` with a text.
fn with_text(
    xml: &str,
    cell: &Cell,
    place: CellReference,
    format: Option<&str>,
    text: &str,
) -> String {
    let prefix = prefix(xml, cell.span.start);
    let start = start_tag(xml, cell, place, format);
    let text = escape_text(text);
    format!(
        "{start} t=\"inlineStr\"><{prefix}is><{prefix}t xml:space=\"preserve\">{text}</{prefix}t></{prefix}is></{prefix}c>"
    )
}

/// A cell for `place` with a string that has no text. Without a value, its row only counts for
/// the numbers of the groups.
fn empty_string(xml: &str, cell: &Cell, place: CellReference, has_value: bool) -> String {
    let start = start_tag(xml, cell, place, None);
    let prefix = prefix(xml, cell.span.start);
    match has_value {
        true => format!("{start} t=\"inlineStr\"><{prefix}is/></{prefix}c>"),
        false => format!("{start} t=\"inlineStr\"/>"),
    }
}

fn start_tag(xml: &str, cell: &Cell, place: CellReference, format: Option<&str>) -> String {
    let format = format.map_or(String::new(), |format| format!(" s=\"{format}\""));
    let name = &xml[cell.span.start..cell.name_end];
    format!("{name} r=\"{place}\"{format}")
}

/// The prefix of the element at a byte with its colon, if it has one.
fn prefix(xml: &str, at: usize) -> &str {
    let name = &xml[at + 1..];
    let end = name.find(|c: char| c == ':' || c == '/' || c == '>' || c.is_ascii_whitespace());
    let colon = end.filter(|end| name[*end..].starts_with(':'));
    colon.map_or("", |colon| &name[..=colon])
}

impl Formula {
    /// Reads the formula in the cell `place`.
    fn parse(
        &self,
        xml: &str,
        place: CellReference,
        sheets: SheetNames<'_>,
    ) -> Result<Option<ParsedFormula>, XmlError> {
        let text = characters(&xml[self.content.clone()]);
        let text = text.map_err(|error| (self.span.start, error))?;
        Ok(ParsedFormula::new(text.into_owned(), place, sheets))
    }

    /// Whether the formula in the cell `place` has another one in it.
    fn refers_to(
        &self,
        xml: &str,
        place: CellReference,
        cell: CellReference,
        sheets: SheetNames<'_>,
    ) -> Result<bool, XmlError> {
        if let Some(shared) = &self.shared {
            let formula = shared.formula.as_ref();
            return Ok(formula.is_some_and(|formula| formula.refers_to(place, cell)));
        }
        let formula = self.parse(xml, place, sheets)?;
        Ok(formula.is_some_and(|formula| formula.refers_to(place, cell)))
    }
}

/// Adds the columns from `first` to `last` to the numbers in an attribute such as `1:3`, or
/// returns nothing if they are there.
fn extend_spans(spans: &str, first: u32, last: u32) -> Option<String> {
    let numbers = spans.split([' ', ':']);
    let numbers: Vec<u32> = numbers.filter_map(|number| number.parse().ok()).collect();
    let (old_first, old_last) = (*numbers.iter().min()?, *numbers.iter().max()?);
    let is_larger = first < old_first || last > old_last;
    is_larger.then(|| format!("{}:{}", old_first.min(first), old_last.max(last)))
}

/// Adds cells to the area that the element at a byte of the XML says.
fn extend_dimension(xml: &str, at: usize, added: Area) -> Result<Option<Edit>, XmlError> {
    let Some((span, area)) = attribute_at(xml, at, "ref")? else {
        return Ok(None);
    };
    let Some(Area { first, last }) = Area::parse(&area) else {
        return Ok(None);
    };
    let all = Area {
        first: CellReference {
            row: first.row.min(added.first.row),
            column: first.column.min(added.first.column),
        },
        last: CellReference {
            row: last.row.max(added.last.row),
            column: last.column.max(added.last.column),
        },
    };
    let is_larger = all != Area { first, last };
    Ok(is_larger.then(|| (span, format!("{}:{}", all.first, all.last))))
}

/// Calls `read` for every row with cells, and returns where the element is that says which cells
/// there are.
fn rows(
    xml: &str,
    read: &mut dyn FnMut(Row) -> Result<(), XmlError>,
) -> Result<Option<usize>, XmlError> {
    let mut reader = Reader::from_str(xml);
    let mut dimension = None;
    let mut in_data = false;
    let (mut number, mut column) = (0_u32, 0_u32);
    let mut row = Row::default();
    loop {
        let start = reader.buffer_position() as usize;
        let event = reader.read_event();
        let event = event.map_err(|error| (start, error.to_string()))?;
        let fail = |message: String| (start, message);
        let is_empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) => match tag.local_name().as_ref() {
                b"dimension" if !in_data => dimension = Some(start),
                b"sheetData" => in_data = !is_empty,
                b"row" if in_data => {
                    let own = attribute(&tag, "r").map_err(fail)?;
                    let own = own.and_then(|own| own.trim().parse().ok());
                    number = own.unwrap_or(number.saturating_add(1));
                    column = 0;
                    row = Row {
                        start,
                        cells: Vec::new(),
                    };
                }
                b"c" if in_data => {
                    let place = attribute(&tag, "r").map_err(fail)?;
                    let place = place.and_then(|place| CellReference::parse(&place));
                    let mut cell = Cell {
                        place: place.unwrap_or(CellReference {
                            row: number.max(1),
                            column: column + 1,
                        }),
                        has_place: place.is_some(),
                        span: start..start,
                        name_end: start + 1 + tag.name().0.len(),
                        content: 0..0,
                        formula: None,
                    };
                    column = cell.place.column;
                    if !is_empty {
                        let content = reader.read_to_end(tag.name());
                        let content = content.map_err(|error| fail(error.to_string()))?;
                        cell.content = content.start as usize..content.end as usize;
                        cell.formula = formula(xml, &cell.content)?;
                    }
                    cell.span.end = reader.buffer_position() as usize;
                    row.cells.push(cell);
                }
                _ => {}
            },
            Event::End(tag) => match tag.local_name().as_ref() {
                b"sheetData" => in_data = false,
                b"row" if in_data && !row.cells.is_empty() => read(std::mem::take(&mut row))?,
                _ => {}
            },
            Event::Eof => return Ok(dimension),
            _ => {}
        }
    }
}

/// The formula in the content of a cell.
fn formula(xml: &str, content: &Range<usize>) -> Result<Option<Formula>, XmlError> {
    let mut reader = Reader::from_str(&xml[content.clone()]);
    loop {
        let start = content.start + reader.buffer_position() as usize;
        let event = reader.read_event();
        let event = event.map_err(|error| (start, error.to_string()))?;
        let fail = |message: String| (start, message);
        let is_empty = matches!(event, Event::Empty(_));
        match event {
            Event::Start(tag) | Event::Empty(tag) if tag.local_name().as_ref() == b"f" => {
                let kind = attribute(&tag, "t").map_err(fail)?;
                let kind = kind.unwrap_or_default();
                let mut group = None;
                if kind == "shared" {
                    group = Some(attribute(&tag, "si").map_err(fail)?.unwrap_or_default());
                }
                let is_first = has_area(&tag);
                let mut own = 0..0;
                if !is_empty {
                    let span = reader.read_to_end(tag.name());
                    let span = span.map_err(|error| fail(error.to_string()))?;
                    own = content.start + span.start as usize..content.start + span.end as usize;
                }
                return Ok(Some(Formula {
                    span: start..content.start + reader.buffer_position() as usize,
                    content: own,
                    is_own: matches!(&*kind, "" | "normal"),
                    group,
                    is_first,
                    shared: None,
                }));
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

/// Whether an element says which cells it is for.
fn has_area(tag: &BytesStart<'_>) -> bool {
    matches!(tag.try_get_attribute("ref"), Ok(Some(_)))
}
