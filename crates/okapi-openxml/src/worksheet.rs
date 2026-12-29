//! Finds the texts in the cells of a worksheet.
//!
//! A worksheet can be much larger than all else in a document, so this goes through the XML
//! only once and keeps nothing but what is needed.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Display;
use std::ops::Range;

use quick_xml::escape::unescape;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use crate::excel_config::SheetRules;
use crate::formulas::can_have_names;
use crate::ranges::{Area, COLUMNS, CellReference, ShownArea, Spans, in_areas};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, String>;

/// Where the text of a cell is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CellText {
    /// The number of a string in the part with those of all worksheets.
    Shared(u32),
    /// The byte in the XML of the worksheet where the element with the text starts.
    Inline(u32),
    /// The cell is one for a string and has none.
    Missing,
    /// The byte where a cell starts that has no text, but can have a value that says something
    /// about the texts of others.
    Value(u32),
}

/// What to read of a worksheet.
#[derive(Clone, Copy, Default)]
pub(crate) struct Wanted<'r> {
    /// Whether to note what only a merge needs.
    pub notes: bool,
    pub formats: bool,
    /// Whether the names of sheets can change.
    pub sheet_names: bool,
    /// The rules for the worksheet, if cells say something about others.
    pub metadata: Option<&'r SheetRules>,
    /// Whether to list the cells that are not for text as well.
    pub all_cells: bool,
}

/// What a worksheet has.
#[derive(Debug, Default)]
pub(crate) struct Worksheet {
    /// The cells for text, by rows and then by columns, and their texts.
    pub cells: Vec<CellReference>,
    pub texts: Vec<CellText>,
    /// The numbers of their formats, or nothing if those were not wanted.
    pub formats: Vec<u32>,
    pub hidden_rows: Spans,
    pub hidden_columns: Spans,
    /// The areas of cells that are merged, by the first of them.
    merged: HashMap<CellReference, Area>,
    /// The cells whose values are the results of formulas in others.
    computed: Vec<Area>,
    /// The cells of others that this shows.
    pub shows: Vec<ShownArea>,
    /// What only a merge needs.
    pub notes: Option<Notes>,
}

/// Where the things are in the XML of a worksheet that a merge can change.
#[derive(Debug, Default)]
pub(crate) struct Notes {
    /// For each cell with a shared string, where the element with its number starts. Any number
    /// for other cells.
    pub values: Vec<u32>,
    /// The formulas that can contain names of columns or fields, or of sheets if those can
    /// change.
    pub formulas: Vec<u32>,
    /// The elements with attributes that refer to sheets, if those can change.
    pub references: Vec<u32>,
    pub has_formulas: bool,
    /// The elements with the settings of a view.
    pub views: Vec<u32>,
    /// Where the list of the views starts, or where it would.
    pub list_of_views: Option<u32>,
}

/// Cells of this worksheet that another one shows, and whether they are visible there.
pub(crate) struct Shown<'w> {
    pub area: &'w ShownArea,
    pub by: &'w Worksheet,
}

impl Shown<'_> {
    fn is_visible(&self, cell: CellReference) -> bool {
        let place = self.area.shown_at(cell);
        !self.by.hidden_rows.contains(place.row) && !self.by.hidden_columns.contains(place.column)
    }
}

/// A cell that is being read.
#[derive(Default)]
struct OpenCell {
    place: Option<CellReference>,
    /// Where the cell starts.
    start: u32,
    kind: Kind,
    format: u32,
    has_formula: bool,
    /// Where its value and its string start.
    value: Option<u32>,
    string: Option<u32>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Kind {
    /// The number of a string.
    Shared,
    /// Text, usually the result of a formula.
    Text,
    /// A string of its own.
    Inline,
    #[default]
    Other,
}

struct Scanner<'x> {
    xml: &'x str,
    reader: Reader<&'x [u8]>,
    wanted: Wanted<'x>,
    sheet: Worksheet,
    hidden_rows: Vec<(u32, u32)>,
    hidden_columns: Vec<(u32, u32)>,
    in_columns: bool,
    in_data: bool,
    /// The number of the current row, and that of the last cell in it.
    row: u32,
    column: u32,
    /// The first cell of the row.
    row_start: usize,
    is_sorted: bool,
    cell: OpenCell,
}

impl Worksheet {
    pub fn read(xml: &str, wanted: Wanted<'_>) -> std::result::Result<Self, XmlError> {
        let mut scanner = Scanner {
            xml,
            reader: Reader::from_str(xml),
            wanted,
            sheet: Self {
                notes: wanted.notes.then(Notes::default),
                ..Self::default()
            },
            hidden_rows: Vec::new(),
            hidden_columns: Vec::new(),
            in_columns: false,
            in_data: false,
            row: 0,
            column: 0,
            row_start: 0,
            is_sorted: true,
            cell: OpenCell::default(),
        };
        match scanner.read() {
            Ok(()) => {
                let mut sheet = scanner.sheet;
                sheet.hidden_rows = scanner.hidden_rows.into_iter().collect();
                sheet.hidden_columns = scanner.hidden_columns.into_iter().collect();
                if let Some(rules) = wanted.metadata.filter(|_| !wanted.all_cells) {
                    sheet.remove_other_values(rules);
                }
                Ok(sheet)
            }
            Err(message) => {
                let at = scanner.reader.buffer_position() as usize;
                Err((at.min(xml.len()), message))
            }
        }
    }

    /// Leaves only those values that say something about others. What is merged is known at the
    /// end.
    fn remove_other_values(&mut self, rules: &SheetRules) {
        let cells = self.cells.iter().zip(&self.texts);
        let keep: Vec<bool> = cells
            .map(|(cell, text)| {
                !matches!(text, CellText::Value(_)) || rules.has_metadata_in(self.area_of(*cell))
            })
            .collect();
        retain(&mut self.cells, &keep);
        retain(&mut self.texts, &keep);
        retain(&mut self.formats, &keep);
        if let Some(notes) = &mut self.notes {
            retain(&mut notes.values, &keep);
        }
    }

    /// Takes what is the result of formulas from the worksheet before some of its cells changed.
    pub fn keep_results(&mut self, before: Self) {
        self.computed = before.computed;
        self.shows = before.shows;
    }

    /// Says for each cell whether its text is left out. `shown` are the cells here that others
    /// show, and `is_hidden` says whether the worksheet is. The hidden rows and columns have to
    /// be here with those that `rules` leave out.
    pub fn excluded(
        &self,
        shown: &[Shown<'_>],
        is_hidden: bool,
        rules: &SheetRules,
    ) -> Result<Vec<bool>> {
        let computed = in_areas(&self.cells, &self.computed, |area| *area, |_, _| true)?;
        let shown = in_areas(
            &self.cells,
            shown,
            |shown| shown.area.area,
            Shown::is_visible,
        )?;
        let cells = self.cells.iter().zip(computed.into_iter().zip(shown));
        Ok(cells
            .map(|(cell, (is_computed, is_shown))| {
                is_computed
                    || rules
                        .targets
                        .as_ref()
                        .is_some_and(|targets| !targets.contains(&cell.column))
                    || match is_shown {
                        // The options still count.
                        true => {
                            self.is_covered(*cell, &rules.left_out_rows, &rules.left_out_columns)
                        }
                        false => {
                            is_hidden
                                || self.is_covered(*cell, &self.hidden_rows, &self.hidden_columns)
                        }
                    }
            })
            .collect())
    }

    /// The area of a cell and those that are merged with it.
    pub fn area_of(&self, cell: CellReference) -> Area {
        let merged = self.merged.get(&cell).copied();
        merged.unwrap_or(Area::of(cell))
    }

    /// Merged cells are left out if all of their rows or columns are.
    pub fn is_covered(&self, cell: CellReference, rows: &Spans, columns: &Spans) -> bool {
        let Area { first, last } = self.area_of(cell);
        rows.cover(first.row, last.row) || columns.cover(first.column, last.column)
    }
}

/// Leaves only those of `items` that `keep` says. There can be none at all.
fn retain<T>(items: &mut Vec<T>, keep: &[bool]) {
    let mut keep = keep.iter();
    items.retain(|_| keep.next().copied().unwrap_or(false));
}

/// The value of a cell that is not a string: what kind it is of, which is nothing for a number,
/// and its text, if it has a value.
pub(crate) fn value_of(
    xml: &str,
    cell: u32,
) -> std::result::Result<Option<(String, String)>, XmlError> {
    let start = cell as usize;
    let mut reader = Reader::from_str(&xml[start..]);
    let mut kind = String::new();
    let mut depth = 0_usize;
    loop {
        let at = start + reader.buffer_position() as usize;
        let fail = |message| (at, message);
        match reader
            .read_event()
            .map_err(|error| fail(error.to_string()))?
        {
            Event::Empty(_) if depth == 0 => return Ok(None),
            Event::Empty(tag) if tag.local_name().as_ref() == b"v" => {
                return Ok(Some((kind, String::new())));
            }
            Event::Start(tag) if depth == 0 => {
                kind = value(&tag, "t")
                    .map_err(fail)?
                    .unwrap_or_default()
                    .into_owned();
                depth += 1;
            }
            Event::Start(tag) if tag.local_name().as_ref() == b"v" => {
                let content = reader.read_to_end(tag.name());
                let content = content.map_err(|error| fail(error.to_string()))?;
                let content = &xml[start + content.start as usize..start + content.end as usize];
                let text = characters(content).map_err(fail)?;
                return Ok(Some((kind, text.trim_matches(|c| c <= ' ').to_owned())));
            }
            Event::Start(_) => depth += 1,
            Event::End(_) if depth == 1 => return Ok(None),
            Event::End(_) => depth -= 1,
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

impl<'x> Scanner<'x> {
    fn read(&mut self) -> Result<()> {
        let mut depth = 0_usize;
        loop {
            let at = self.reader.buffer_position();
            let event = self.reader.read_event();
            match event.map_err(|error| error.to_string())? {
                Event::Start(tag) => {
                    depth += 1;
                    self.note(&tag, at, depth)?;
                    if self.start(&tag, at, false)? {
                        depth -= 1;
                    }
                }
                Event::Empty(tag) => {
                    self.note(&tag, at, depth + 1)?;
                    self.start(&tag, at, true)?;
                    self.end(tag.local_name().as_ref());
                }
                Event::End(tag) => {
                    // The parser refuses an end without a start.
                    depth -= 1;
                    self.end(tag.local_name().as_ref());
                }
                Event::Eof if depth == 0 => return Ok(()),
                Event::Eof => return Err("the document ends too early".to_owned()),
                _ => {}
            }
        }
    }

    /// Notes where an element inside of `depth - 1` others is, if a merge can need that.
    fn note(&mut self, tag: &BytesStart<'x>, at: u64, depth: usize) -> Result<()> {
        let Some(notes) = &mut self.sheet.notes else {
            return Ok(());
        };
        let name = tag.local_name();
        let with_sheets = self.wanted.sheet_names;
        let is_before = matches!(name.as_ref(), b"sheetPr" | b"dimension");
        if depth == 2 && !is_before && notes.list_of_views.is_none() {
            notes.list_of_views = Some(position(at)?);
        }
        match name.as_ref() {
            b"sheetView" => notes.views.push(position(at)?),
            b"f" if self.in_data => {
                notes.has_formulas = true;
                if may_have_names(&self.xml[at as usize..], true, with_sheets) {
                    notes.formulas.push(position(at)?);
                }
            }
            // Those of conditional formats and of rules for values. In an extension of Excel,
            // the formula is in an element of its own.
            b"f" | b"formula" | b"formula1" | b"formula2" => {
                if may_have_names(&self.xml[at as usize..], false, with_sheets) {
                    notes.formulas.push(position(at)?);
                }
            }
            // The first two can also be about another document.
            b"hyperlink" | b"dataRef" if with_sheets && !has_relationship(tag) => {
                notes.references.push(position(at)?);
            }
            b"cfvo" | b"controlPr" if with_sheets && tag.iter().any(|b| b"!&".contains(b)) => {
                notes.references.push(position(at)?);
            }
            _ => {}
        }
        Ok(())
    }

    /// Reads a start tag at the byte `at`, and says whether that went to the end of the element.
    fn start(&mut self, tag: &BytesStart<'x>, at: u64, is_empty: bool) -> Result<bool> {
        match tag.local_name().as_ref() {
            b"c" if self.in_data => self.start_cell(tag, at)?,
            // The first one counts, as an extension of the cell comes after its value.
            b"v" if self.in_data => {
                self.cell.value.get_or_insert(position(at)?);
            }
            b"is" if self.in_data => {
                self.cell.string.get_or_insert(position(at)?);
                return self.skip(tag, is_empty);
            }
            b"f" if self.in_data => {
                self.cell.has_formula = true;
                return self.formula(tag, is_empty);
            }
            b"row" if self.in_data => self.start_row(tag)?,
            b"sheetData" => self.in_data = true,
            b"cols" => self.in_columns = true,
            b"col" if self.in_columns && is_hidden(tag)? => {
                let number = |name| match value(tag, name)? {
                    Some(number) => row_or_column(&number),
                    None => Err(format!("a <col> has no {name}")),
                };
                self.hidden_columns.push((number("min")?, number("max")?));
            }
            b"mergeCell" => {
                let area = area(tag)?.ok_or("a <mergeCell> has no ref")?;
                self.sheet.merged.entry(area.first).or_insert(area);
            }
            _ => {}
        }
        Ok(false)
    }

    /// Goes to the end of an element that is not empty.
    fn skip(&mut self, tag: &BytesStart<'x>, is_empty: bool) -> Result<bool> {
        if !is_empty {
            let end = self.reader.read_to_end(tag.name());
            end.map_err(|error| error.to_string())?;
        }
        Ok(!is_empty)
    }

    fn end(&mut self, name: &[u8]) {
        match name {
            b"c" if self.in_data => self.end_cell(),
            b"row" if self.in_data => self.end_row(),
            b"sheetData" => self.in_data = false,
            b"cols" => self.in_columns = false,
            _ => {}
        }
    }

    fn start_row(&mut self, tag: &BytesStart<'_>) -> Result<()> {
        self.row = match value(tag, "r")? {
            Some(row) => row_or_column(&row)?,
            None => self.row.saturating_add(1),
        };
        self.column = 0;
        self.row_start = self.sheet.cells.len();
        self.is_sorted = true;
        if is_hidden(tag)? {
            self.hidden_rows.push((self.row, self.row));
        }
        Ok(())
    }

    fn end_row(&mut self) {
        if !std::mem::replace(&mut self.is_sorted, true) {
            let cells = self.sheet.cells.split_off(self.row_start);
            let texts = self.sheet.texts.split_off(self.row_start);
            let split = |numbers: &mut Vec<u32>| match self.wanted.formats {
                true => numbers.split_off(self.row_start),
                false => vec![0; cells.len()],
            };
            let formats = split(&mut self.sheet.formats);
            let values = self.sheet.notes.as_mut();
            let values = values.map(|notes| notes.values.split_off(self.row_start));
            let values = values.unwrap_or_else(|| vec![0; cells.len()]);
            let row = cells
                .into_iter()
                .zip(texts)
                .zip(formats.into_iter().zip(values));
            let mut row: Vec<_> = row.collect();
            // The last of two cells with the same place counts, but one with a text before
            // others.
            row.sort_by_key(|((cell, text), _)| (cell.column, !matches!(text, CellText::Value(_))));
            row.reverse();
            row.dedup_by_key(|((cell, _), _)| cell.column);
            for ((cell, text), (format, value)) in row.into_iter().rev() {
                self.add_cell(cell, text, format, value);
            }
        }
    }

    fn add_cell(&mut self, cell: CellReference, text: CellText, format: u32, value: u32) {
        self.sheet.cells.push(cell);
        self.sheet.texts.push(text);
        if self.wanted.formats {
            self.sheet.formats.push(format);
        }
        if let Some(notes) = &mut self.sheet.notes {
            notes.values.push(value);
        }
    }

    fn start_cell(&mut self, tag: &BytesStart<'_>, at: u64) -> Result<()> {
        let mut cell = OpenCell {
            start: position(at)?,
            ..OpenCell::default()
        };
        for attribute in tag.attributes().with_checks(false) {
            let attribute = attribute.map_err(|error| error.to_string())?;
            match attribute.key.as_ref() {
                b"r" => {
                    let place = str::from_utf8(&attribute.value).unwrap_or_default();
                    let known = CellReference::parse(place);
                    cell.place = Some(known.ok_or_else(|| format!("there is no cell '{place}'"))?);
                }
                b"t" => {
                    cell.kind = match &*attribute.value {
                        b"s" => Kind::Shared,
                        b"str" => Kind::Text,
                        b"inlineStr" => Kind::Inline,
                        _ => Kind::Other,
                    };
                }
                // A format that is not there is the first one.
                b"s" if self.wanted.formats => {
                    let number = str::from_utf8(&attribute.value).unwrap_or_default();
                    cell.format = number.trim().parse().unwrap_or(0);
                }
                _ => {}
            }
        }
        // The place of a cell can be left out.
        let place = cell.place.get_or_insert(CellReference {
            row: self.row.max(1),
            column: self.column + 1,
        });
        if place.column > COLUMNS {
            return Err(format!("a row has more than {COLUMNS} cells"));
        }
        self.column = place.column;
        self.cell = cell;
        Ok(())
    }

    fn end_cell(&mut self) {
        let cell = std::mem::take(&mut self.cell);
        let text = match (cell.kind, cell.value, cell.string) {
            (Kind::Shared, value, _) => {
                let number = value.and_then(|value| shared(&self.xml[value as usize..]));
                Some(number.map_or(CellText::Missing, CellText::Shared))
            }
            (Kind::Inline, _, string) => Some(string.map_or(CellText::Missing, CellText::Inline)),
            (Kind::Text, Some(value), _) if !cell.has_formula => Some(CellText::Inline(value)),
            _ if self.wanted.metadata.is_some() || self.wanted.all_cells => {
                Some(CellText::Value(cell.start))
            }
            _ => None,
        };
        if let (Some(place), Some(text)) = (cell.place, text) {
            let row = &self.sheet.cells[self.row_start..];
            self.is_sorted &= row.last().is_none_or(|last| last.column < place.column);
            self.add_cell(place, text, cell.format, cell.value.unwrap_or_default());
        }
    }
}

/// The number in the `<v>` that `xml` starts with.
fn shared(xml: &str) -> Option<u32> {
    let parse = |number: &str| {
        let number = number.trim();
        let number = number.split_once('.').map_or(number, |(number, _)| number);
        number.parse().ok()
    };
    let (tag, content) = xml.split_once('>')?;
    // Nearly all have digits and nothing else.
    let (number, rest) = content.split_once('<')?;
    if rest.starts_with('/') && !tag.ends_with('/') && !number.contains(['&', '>']) {
        return parse(number);
    }
    // An empty element has no number.
    let number = characters(&xml[content_at(xml, 0)?]).ok()?;
    parse(&number)
}

/// The text in the content of an element.
pub(crate) fn characters(content: &str) -> Result<Cow<'_, str>> {
    let fail = |error: &dyn Display| error.to_string();
    if !content.contains('<') {
        return unescape(content).map_err(|error| fail(&error));
    }
    let mut reader = Reader::from_str(content);
    let mut characters = String::new();
    loop {
        match reader.read_event().map_err(|error| fail(&error))? {
            Event::Text(text) => {
                characters.push_str(str::from_utf8(&text).map_err(|error| fail(&error))?);
            }
            Event::CData(text) => {
                characters.push_str(str::from_utf8(&text).map_err(|error| fail(&error))?);
            }
            Event::GeneralRef(name) => {
                let name = str::from_utf8(&name).map_err(|error| fail(&error))?;
                let reference = format!("&{name};");
                characters.push_str(&unescape(&reference).map_err(|error| fail(&error))?);
            }
            Event::Eof => return Ok(characters.into()),
            _ => {}
        }
    }
}

impl Scanner<'_> {
    /// Reads a formula to its end if its results are in other cells as well.
    fn formula(&mut self, tag: &BytesStart<'_>, is_empty: bool) -> Result<bool> {
        let is_array = match value(tag, "t")?.as_deref() {
            Some("array") => true,
            Some("dataTable") => false,
            _ => return Ok(false),
        };
        let Some(area) = area(tag)? else {
            return Ok(false);
        };
        self.sheet.computed.push(area);
        if is_empty {
            return Ok(false);
        }
        let content = self.reader.read_to_end(tag.name());
        let content = content.map_err(|error| error.to_string())?;
        let content = &self.xml[content.start as usize..content.end as usize];
        let formula = characters(content)?;
        if is_array {
            let shown = ShownArea::of_formula(area, formula.trim());
            self.sheet.shows.extend(shown);
        }
        Ok(true)
    }
}

/// Where the content of the element is that starts at a byte of the XML, if it has any.
pub(crate) fn content_at(xml: &str, at: usize) -> Option<Range<usize>> {
    let mut reader = Reader::from_str(&xml[at..]);
    let Ok(Event::Start(tag)) = reader.read_event() else {
        return None;
    };
    let content = reader.read_to_end(tag.name()).ok()?;
    Some(at + content.start as usize..at + content.end as usize)
}

/// Whether there can be names of columns in the formula that `xml` starts with, or of sheets if
/// they count as well. It counts only `with_markup` if there are comments and such in it.
fn may_have_names(xml: &str, with_markup: bool, with_sheets: bool) -> bool {
    let Some((tag, content)) = xml.split_once('>') else {
        return false;
    };
    let (formula, rest) = content.split_once('<').unwrap_or((content, ""));
    // With other markup, such as a comment, or characters written as numbers, a closer look is
    // needed.
    let has_markup = !rest.starts_with('/');
    let may_have = can_have_names(formula)
        || formula.contains("&#")
        || (with_sheets && formula.contains('!'))
        || has_markup;
    !tag.ends_with('/') && may_have && (with_markup || !has_markup)
}

/// The value of an attribute without a prefix.
fn value<'t>(tag: &'t BytesStart<'_>, name: &str) -> Result<Option<Cow<'t, str>>> {
    for attribute in tag.attributes().with_checks(false) {
        let attribute = attribute.map_err(|error| error.to_string())?;
        if attribute.key.as_ref() == name.as_bytes() {
            let value = attribute.normalized_value(XmlVersion::Implicit1_0);
            return value.map(Some).map_err(|error| error.to_string());
        }
    }
    Ok(None)
}

/// Whether an element refers to another part or document.
fn has_relationship(tag: &BytesStart<'_>) -> bool {
    let mut attributes = tag.attributes();
    let mut attributes = attributes.with_checks(false).flatten();
    attributes.any(|attribute| attribute.key.local_name().as_ref() == b"id")
}

fn is_hidden(tag: &BytesStart<'_>) -> Result<bool> {
    Ok(matches!(
        value(tag, "hidden")?.as_deref(),
        Some("1" | "true" | "on")
    ))
}

/// The cells that an element is about.
fn area(tag: &BytesStart<'_>) -> Result<Option<Area>> {
    let area = value(tag, "ref")?;
    let area =
        area.map(|area| Area::parse(&area).ok_or_else(|| format!("there is no range '{area}'")));
    area.transpose()
}

fn row_or_column(number: &str) -> Result<u32> {
    let known = number.trim().parse();
    known.map_err(|_| format!("there is no row or column '{number}'"))
}

/// A place in a part, which is never larger than 4 GB.
fn position(at: u64) -> Result<u32> {
    at.try_into()
        .map_err(|_| "the part is too large".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(xml: &str) -> Worksheet {
        Worksheet::read(xml, Wanted::default()).unwrap()
    }

    /// The cells with text, those left out with a minus.
    fn show(sheet: &Worksheet, shown: &[Shown<'_>], is_hidden: bool) -> String {
        let rules = SheetRules::default();
        let excluded = sheet.excluded(shown, is_hidden, &rules).unwrap();
        let cells = sheet.cells.iter().zip(excluded);
        let cells = cells.map(|(cell, is_excluded)| match is_excluded {
            true => format!("-{cell}"),
            false => cell.to_string(),
        });
        cells.collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn texts_are_in_strings() {
        let xml = concat!(
            r#"<x:worksheet xmlns:x="urn:x"><x:sheetData><x:row>"#,
            r#"<x:c t="s"><x:v> 7 </x:v></x:c>"#,
            r#"<x:c t="s"><x:v>8.0</x:v></x:c>"#,
            r#"<x:c t="inlineStr"><x:is><x:t>inline</x:t></x:is></x:c>"#,
            r#"<x:c t="str"><x:v>text</x:v></x:c>"#,
            r#"<x:c t="str"><x:f>A1</x:f><x:v>result</x:v></x:c>"#,
            r#"<x:c><x:v>1</x:v></x:c>"#,
            r#"<x:c t="s"/><x:c t="s"><x:v/></x:c>"#,
            r#"</x:row><x:row><x:c t="s"><x:v>9</x:v></x:c></x:row>"#,
            r#"<x:row r="9"><x:c r="C9" t="s"><x:v>1</x:v></x:c><x:c t="s"><x:v>2</x:v></x:c></x:row>"#,
            r#"</x:sheetData></x:worksheet>"#,
        );
        let sheet = read(xml);
        assert_eq!(show(&sheet, &[], false), "A1 B1 C1 D1 G1 H1 A2 C9 D9");
        assert_eq!(
            show(&sheet, &[], true),
            "-A1 -B1 -C1 -D1 -G1 -H1 -A2 -C9 -D9"
        );
        let at = |text| CellText::Inline(xml.find(text).unwrap() as u32);
        assert_eq!(
            sheet.texts,
            [
                CellText::Shared(7),
                CellText::Shared(8),
                at("<x:is>"),
                at("<x:v>text"),
                CellText::Missing,
                CellText::Missing,
                CellText::Shared(9),
                CellText::Shared(1),
                CellText::Shared(2),
            ]
        );
    }

    #[test]
    fn numbers_of_strings_can_have_any_form() {
        for (xml, number) in [
            ("<v>12</v>", Some(12)),
            ("<x:v>\n 3.0 </x:v>", Some(3)),
            ("<v>&#49;2</v>", Some(12)),
            ("<v><![CDATA[1]]>7</v>", Some(17)),
            ("<v><!-- 5 -->6</v>", Some(6)),
            ("<v a='>'>4</v>", Some(4)),
            ("<v/>8<v>9</v>", None),
            ("<v></v>", None),
            ("<v>-1</v>", None),
            ("<v>1", None),
            ("<v>&#49;", None),
        ] {
            assert_eq!(shared(xml), number, "{xml}");
        }
    }

    #[test]
    fn the_first_value_counts() {
        let sheet = read(concat!(
            r#"<w><sheetData><row r="2"><c t="s"><v>1</v><extLst><v>2</v></extLst></c>"#,
            r#"<c t="str"><v>x</v><v>y</v></c></row></sheetData></w>"#,
        ));
        let first = "<w><sheetData><row r=\"2\"><c t=\"s\"><v>1</v><extLst><v>2</v></extLst></c><c t=\"str\">";
        let first = CellText::Inline(first.len() as u32);
        assert_eq!(sheet.texts, [CellText::Shared(1), first]);
    }

    #[test]
    fn formulas_can_have_comments_and_sections() {
        let formula = "<c r=\"A1\" t=\"str\"><f t=\"array\" ref=\"A1:A1\">{}</f><v>x</v></c>";
        for (text, is_shown) in [
            ("Data!A1:A1", true),
            ("<!-- a & b -->Data!A1:A1", true),
            ("<![CDATA[Data!A1:A1]]>", true),
            ("<![CDATA[A1&B1]]>", false),
            ("Data!$$A1", false),
        ] {
            let cell = formula.replace("{}", text);
            let sheet = read(&format!(
                "<w><sheetData><row r=\"1\">{cell}</row></sheetData></w>"
            ));
            assert_eq!(!sheet.shows.is_empty(), is_shown, "{text}");
        }
    }

    #[test]
    fn cells_can_be_in_any_order() {
        let sheet = read(concat!(
            r#"<w><sheetData><row r="1"><c r="AA1" t="s"><v>1</v></c><c r="B1" t="s"><v>2</v></c>"#,
            r#"<c r="C1" t="s"><v>3</v></c><c r="B1" t="s"><v>4</v></c></row>"#,
            r#"<row r="2"><c r="A2" t="s"><v>5</v></c></row></sheetData></w>"#,
        ));
        assert_eq!(show(&sheet, &[], false), "B1 C1 AA1 A2");
        assert_eq!(sheet.texts[0], CellText::Shared(4));
    }

    fn cells(rows: &str, before: &str, after: &str) -> String {
        let rows = rows.split_whitespace().map(|row| {
            let (hidden, row) = match row.strip_prefix('-') {
                Some(row) => (" hidden=\"1\"", row),
                None => ("", row),
            };
            let cells =
                ["A", "B", "C"].map(|column| format!(r#"<c r="{column}{row}" t="s"><v>0</v></c>"#));
            format!(r#"<row r="{row}"{hidden}>{}</row>"#, cells.concat())
        });
        let rows: String = rows.collect();
        format!("<w>{before}<sheetData>{rows}</sheetData>{after}</w>")
    }

    #[test]
    fn hidden_cells_are_left_out() {
        let columns = r#"<cols><col min="2" max="2" hidden="true"/><col min="3" max="3"/></cols>"#;
        let sheet = read(&cells("1 -2", columns, ""));
        assert_eq!(show(&sheet, &[], false), "A1 -B1 C1 -A2 -B2 -C2");
        // Part of the merged cell is visible.
        let merged = r#"<mergeCells><mergeCell ref="B1:C1"/><mergeCell ref="A2:A3"/></mergeCells>"#;
        let sheet = read(&cells("1 -2 -3", columns, merged));
        assert_eq!(show(&sheet, &[], false), "A1 B1 C1 -A2 -B2 -C2 -A3 -B3 -C3");
    }

    #[test]
    fn array_formulas_show_hidden_cells() {
        let formula = |formula: &str| {
            format!(
                r#"<w><sheetData><row r="1"><c r="A1" t="str"><f t="array" ref="A1:B2">{formula}</f><v>x</v></c>"#
            ) + r#"<c r="B1" t="str"><v>y</v></c><c r="C1" t="str"><v>z</v></c></row>"#
                + r#"<row r="2" hidden="1"/></sheetData></w>"#
        };
        let formula = read(&formula("Data!$A$1:$C$3"));
        // The results of the formula are not texts of their own.
        assert_eq!(show(&formula, &[], false), "-B1 C1");
        let data = read(&cells("1 2 3", "", ""));
        let shown = formula
            .shows
            .iter()
            .map(|area| Shown { area, by: &formula });
        let shown: Vec<_> = shown.collect();
        assert_eq!(shown[0].area.sheet, "data");
        // The formula has two columns, and its second row is hidden.
        assert_eq!(
            show(&data, &shown, true),
            "A1 B1 -C1 -A2 -B2 -C2 -A3 -B3 -C3"
        );
    }

    #[test]
    fn broken_worksheets_are_errors() {
        for xml in [
            "<w><sheetData>",
            r#"<w><sheetData><row><c r="7"/></row></sheetData></w>"#,
            r#"<w><sheetData><row r="x"/></sheetData></w>"#,
            r#"<w><mergeCell ref="A1:"/></w>"#,
            &format!(
                "<w><sheetData><row>{}</row></sheetData></w>",
                "<c/>".repeat(16_385)
            ),
        ] {
            assert!(Worksheet::read(xml, Wanted::default()).is_err(), "{xml}");
        }
    }
}
