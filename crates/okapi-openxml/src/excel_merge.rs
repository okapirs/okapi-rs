//! Writes the translations into Excel documents.

use std::collections::{BTreeMap, HashMap, HashSet};

use okapi_core::{
    Edits, FOUND_CODE_TYPE, IssueKind, MergeIssue, MergeReport, ResourceId, TextFragment, TextUnit,
    Translations,
};

use crate::columns::{set_texts, split_joined};
use crate::document::{PartEvent, edited, malformed, part_id};
use crate::document_properties;
use crate::excel::{
    Content, ExcelFilter, MAX_TEXT, PartKind, Sheet, UnitCell, Workbook, count_uses, read_strings,
    too_much_text, uses,
};
use crate::formulas::Names;
use crate::links;
use crate::locale::Locale;
use crate::merge::{PartMerge, escape_attribute, escape_text, is_forbidden, text_with_codes};
use crate::package::{Package, PackageError, Part, relationships_part};
use crate::part;
use crate::ranges::{fold_case, in_areas};
use crate::sheet_names::{self, ATTRIBUTES, rename_references};
use crate::strings::{Rules, Strings, unit_of};
use crate::symbols::{Namespace, Symbols};
use crate::tables::{CellPlace, CellTexts, Header, Tables, change, rename_formula};
use crate::tokens::{Kind, Tokens, children};
use crate::worksheet::{CellText, Wanted, Worksheet, characters, content_at};
use crate::xml::{XmlError, attribute_at, element_at, name_at, root_at, set_attribute};

type Result<T> = std::result::Result<T, PackageError>;

/// A string with one of its translations.
struct Variant {
    /// Its element, or nothing if there is no way to write it.
    xml: Option<String>,
    /// How much of it can come from the original.
    copied: usize,
    issues: Vec<IssueKind>,
    cells: Vec<UnitCell>,
}

/// An element of a new string is hardly larger than this. All the rest is from the original or
/// from the translation.
const ELEMENT: usize = 200;

/// The name of a column can have 255 characters, so more than this makes no difference.
const MAX_HEADER: usize = 10_000;

/// The cells whose translation differs from their text.
#[derive(Default)]
struct ChangedCells {
    /// By the numbers of their strings.
    shared: BTreeMap<u32, Vec<UnitCell>>,
    /// Those with strings of their own, by the numbers of the worksheets.
    inline: BTreeMap<u32, Vec<UnitCell>>,
}

/// What the cells get.
struct CellWriter<'m> {
    rules: Rules<'m>,
    translations: &'m Translations,
    headers: &'m HashMap<CellPlace, Header>,
    contents: &'m [Content],
    /// What the identifiers of the units start with.
    id: String,
}

impl ExcelFilter {
    /// The document with its translations. Everything else keeps its bytes.
    ///
    /// If only some of the cells with a string change, or in different ways, the new strings
    /// come after the others. The names of columns in tables, in formulas and pivot tables
    /// change with the headers that they are from.
    pub fn merge(
        &self,
        package: &Package<'_>,
        translations: &Translations,
    ) -> Result<(Vec<u8>, MergeReport)> {
        let mut report = MergeReport::default();
        let mut symbols = Symbols::default();
        let locale = Locale::of(translations);
        let locale = locale.as_ref();
        let config = &self.config.common;
        let strings = read_strings(package)?;
        let workbook = self.workbook(package, &strings, &mut symbols, true)?;
        let Workbook {
            sheets, contents, ..
        } = &workbook;
        let tables = Tables::read(package, sheets)?;
        let mut can_be_name = Vec::with_capacity(sheets.len());
        for (number, (sheet, content)) in sheets.iter().zip(contents).enumerate() {
            let cells = &content.sheet.cells;
            let found = in_areas(cells, &tables.areas(number), |area| *area, |_, _| true);
            can_be_name.push(found.map_err(|message| malformed(&sheet.part, "", (0, message)))?);
        }

        let mut changed_cells = ChangedCells::default();
        let mut texts = CellTexts::new();
        // If cells share the units of their strings: the number of the unit for each string that
        // changes, and the texts of a header.
        let mut units: HashMap<u32, (u32, (String, String))> = HashMap::new();
        // The translations of cells whose units have the text of another one as their source.
        let mut joined: Option<Translations> = None;
        let mut sink = |event: PartEvent<'_>, cell: Option<UnitCell>| {
            let (PartEvent::TextUnit(mut unit), Some(cell)) = (event, cell) else {
                return;
            };
            let mut translations = translations;
            if unit.target.is_some() {
                let split = split_joined(&unit, cell.codes_of_source, translations, &mut report);
                let Some((own, translated)) = split else {
                    return;
                };
                let all = joined.get_or_insert_with(|| translations.clone());
                all.units.insert(own.id.to_string(), translated);
                translations = all;
                unit = own;
            }
            let before = report.issues.len();
            let target = translations.target_of(&unit, &mut report);
            for issue in &mut report.issues[before..] {
                if let IssueKind::MissingCode(id)
                | IssueKind::UnknownCode(id)
                | IssueKind::RepeatedCode(id) = &mut issue.kind
                {
                    // As in the XLIFF.
                    let number: Option<u32> = id.parse().ok();
                    if let Some(number) = number {
                        *id = number.saturating_add(cell.codes_of_source).to_string();
                    }
                }
            }
            let Some((target, _)) = target else {
                return;
            };
            let (sheet, index) = (cell.sheet as usize, cell.cell as usize);
            let texts_of_cell = || {
                let old = text_with_found(&unit, &unit.source);
                // What cannot be written makes no difference between two names.
                let new = text_with_found(&unit, &target);
                (old, new.replace(is_forbidden, ""))
            };
            let text = contents[sheet].sheet.texts[index];
            if let CellText::Shared(string) = text
                && !self.config.translate_copies
            {
                units.insert(string, (cell.unit, texts_of_cell()));
                return;
            }
            if can_be_name[sheet][index] {
                texts.insert(place_of(contents, cell), texts_of_cell());
            }
            let list = match text {
                CellText::Shared(string) => changed_cells.shared.entry(string),
                _ => changed_cells.inline.entry(cell.sheet),
            };
            list.or_default().push(cell);
        };
        self.cells(&strings, &workbook, &mut symbols, &mut sink)?;
        let mut size = 0;
        for (sheet, content) in contents.iter().enumerate().filter(|_| !units.is_empty()) {
            let cells = content.sheet.texts.iter().zip(&content.is_excluded);
            for (index, (text, is_excluded)) in cells.enumerate() {
                let CellText::Shared(string) = text else {
                    continue;
                };
                let Some((unit, texts_of_cell)) = units.get(string).filter(|_| !is_excluded) else {
                    continue;
                };
                let cell = UnitCell {
                    sheet: sheet as u32,
                    cell: index as u32,
                    unit: *unit,
                    codes_of_source: 0,
                };
                if can_be_name[sheet][index] {
                    size += texts_of_cell.0.len() + texts_of_cell.1.len();
                    if size > MAX_TEXT {
                        return Err(too_much_text(&sheets[sheet].part));
                    }
                    texts.insert(place_of(contents, cell), texts_of_cell.clone());
                }
                changed_cells.shared.entry(*string).or_default().push(cell);
            }
        }
        drop(units);
        // The names that the texts of other cells took the place of, without a translation.
        let mut untranslated = HashSet::new();
        for (sheet, content) in contents.iter().enumerate() {
            for name in &content.names {
                let place = (sheet, name.place.row, name.place.column);
                let text = texts.entry(place).or_insert_with(|| {
                    untranslated.insert(place);
                    (String::new(), name.new.clone())
                });
                text.0.clone_from(&name.old);
            }
        }

        let mut new = tables.rename(&texts);
        let mut sheet_names = Vec::new();
        if self.config.translate_sheet_names {
            let with_hidden = self.config.translate_hidden;
            sheet_names = sheet_names::translate(package, with_hidden, translations, &mut report)?;
            new.names.sheets = sheet_names::renames(&sheet_names);
            let all = sheet_names.iter().map(|(old, _)| fold_case(old));
            new.names.all_sheets = all.collect();
        }
        let writer = CellWriter {
            rules: Rules {
                keeps_codes: true,
                ..self.rules(&workbook, true)
            },
            translations: joined.as_ref().unwrap_or(translations),
            headers: &new.headers,
            contents,
            id: part_id(&strings.part),
        };
        let mut changed: Vec<(String, Vec<u8>)> = Vec::new();
        let mut numbers = vec![Vec::new(); sheets.len()];
        if !changed_cells.shared.is_empty() {
            let part = package.read(&strings.part)?;
            let used = all_uses(package, contents, strings.places.len())?;
            let mut merge = PartMerge::new(
                (&strings.part, &part.text),
                translations,
                locale,
                config,
                &mut report,
            );
            let cells = &changed_cells.shared;
            writer
                .shared(
                    &strings.places,
                    &used,
                    cells,
                    &mut merge,
                    &mut symbols,
                    &mut numbers,
                )
                .map_err(|error| malformed(&strings.part, &part.text, error))?;
            let edits = merge.edits;
            changed.extend(edited(&strings.part, part, edits)?);
        }
        drop(strings);

        for (number, (sheet, content)) in (0..).zip(sheets.iter().zip(contents)) {
            let numbers = &numbers[number as usize];
            let inline = changed_cells
                .inline
                .get(&number)
                .map_or(&[][..], Vec::as_slice);
            let Some(notes) = &content.sheet.notes else {
                continue;
            };
            let can_have_names = !notes.formulas.is_empty() || !notes.references.is_empty();
            let has_names = can_have_names && !new.names.is_empty();
            let right_to_left = locale.and_then(Locale::right_to_left);
            let is_same = !content.is_changed && numbers.is_empty() && inline.is_empty();
            if is_same && !has_names && right_to_left.is_none() {
                continue;
            }
            let mut part = package.read(&sheet.part)?;
            if let Some(xml) = content.xml.as_ref().filter(|_| content.is_changed) {
                part.text.clone_from(xml);
            }
            let text = &part.text;
            let mut merge = PartMerge::new(
                (&sheet.part, text),
                translations,
                locale,
                config,
                &mut report,
            );
            writer
                .inline(text, inline, &mut merge, &mut symbols)
                .and_then(|()| change_sheet(text, sheet, content, numbers, &new.names, &mut merge))
                .and_then(|()| match right_to_left {
                    Some(right_to_left) => change_views(text, content, right_to_left, &mut merge),
                    None => Ok(()),
                })
                .map_err(|error| malformed(&sheet.part, text, error))?;
            let edits = merge.edits;
            if !content.is_changed {
                changed.extend(edited(&sheet.part, part, edits)?);
                continue;
            }
            let fail = |error| malformed(&sheet.part, text, error);
            let text = edits.apply(text).map_err(|error| PackageError::Part {
                part: sheet.part.clone(),
                error,
            })?;
            // The names that do not get the text as it is.
            let mut names = HashMap::new();
            for name in &content.names {
                let place = (number as usize, name.place.row, name.place.column);
                let text = match new.headers.get(&place) {
                    Some(Header::Kept) => name.old.clone(),
                    Some(Header::Numbered(added)) if untranslated.contains(&place) => {
                        format!("{}{added}", name.new)
                    }
                    _ => continue,
                };
                names.insert(name.place, text);
            }
            let text = match names.is_empty() {
                true => text,
                false => set_texts(&text, &names).map_err(fail)?,
            };
            let encoding = part.encoding;
            let part = Part { text, encoding };
            changed.push((sheet.part.clone(), part.into_bytes()));
        }
        changed.extend(tables.write(package, &new)?);

        let mut notes = contents
            .iter()
            .filter_map(|content| content.sheet.notes.as_ref());
        let has_results = !changed.is_empty() && notes.any(|notes| notes.has_formulas);
        changed.extend(change_workbook(
            package,
            &new.names,
            &sheet_names,
            has_results,
        )?);
        if let Some(right_to_left) = locale.and_then(Locale::right_to_left) {
            changed.extend(change_styles(package, right_to_left)?);
        }

        for (name, kind) in self.other_parts(package, &workbook) {
            let part = package.read(name)?;
            let text = &part.text;
            let mut merge = PartMerge::new((name, text), translations, locale, config, &mut report);
            let namespace = package.namespace();
            self.merge_part(
                (name, namespace),
                kind,
                text,
                &workbook,
                &mut merge,
                &mut symbols,
            )
            .map_err(|error| malformed(name, text, error))?;
            let edits = merge.edits;
            changed.extend(edited(name, part, edits)?);
        }
        rename_references(package, &new.names, &mut changed)?;
        if contents.iter().any(|content| content.has_other_formulas) {
            remove_order(package, &mut changed)?;
        }
        let changed = changed.iter().map(|(name, part)| (&**name, &**part));
        let document = package.replace(&changed.collect::<Vec<_>>())?;
        Ok((document, report))
    }

    /// Changes a part with texts that are not in cells. It has a name, and relationships in the
    /// document have a namespace.
    fn merge_part(
        &self,
        (name, namespace): (&str, &str),
        kind: PartKind,
        text: &str,
        workbook: &Workbook,
        merge: &mut PartMerge<'_>,
        symbols: &mut Symbols,
    ) -> std::result::Result<(), XmlError> {
        if kind == PartKind::Properties {
            return document_properties::extract(text, symbols, &mut |unit| {
                merge.property(text, &unit);
            });
        }
        let tokens = Tokens::new(text, symbols)?;
        let id = part_id(name);
        let mut result = Ok(());
        if kind == PartKind::Links {
            links::extract(&tokens, namespace, &id, &mut |unit| {
                if result.is_ok() {
                    result = merge.units(&tokens, symbols, &mut vec![unit]);
                }
            })?;
            return result;
        }
        merge.start(&tokens, None)?;
        let options = self.options(&id, kind, &workbook.palette, true);
        part::read(&tokens, symbols, options, &mut |mut units, symbols| {
            if result.is_ok() {
                result = merge.units(&tokens, symbols, &mut units);
            }
        })?;
        result
    }
}

/// A text of a cell without the codes for its formatting, but with what a rule made codes of.
fn text_with_found(unit: &TextUnit<'_>, text: &TextFragment<'_>) -> String {
    let codes = unit.source.codes.iter();
    let codes = codes.filter(|code| code.code_type == FOUND_CODE_TYPE);
    text_with_codes(codes, text, MAX_HEADER)
}

fn place_of(contents: &[Content], cell: UnitCell) -> CellPlace {
    let place = contents[cell.sheet as usize].sheet.cells[cell.cell as usize];
    (cell.sheet as usize, place.row, place.column)
}

/// The numbers of strings that cells have.
struct Used {
    /// How many cells have each of those that are there.
    uses: Vec<u32>,
    /// Those that are not there.
    missing: HashSet<usize>,
}

/// The strings of the cells in all kinds of sheets.
fn all_uses(package: &Package<'_>, contents: &[Content], strings: usize) -> Result<Used> {
    let mut uses = uses(contents, strings);
    let mut missing = HashSet::new();
    let mut add_missing = |sheet: &Worksheet| {
        let numbers = sheet.texts.iter().filter_map(|text| match text {
            CellText::Shared(number) => Some(*number as usize),
            _ => None,
        });
        missing.extend(numbers.filter(|number| *number >= strings));
    };
    for content in contents {
        add_missing(&content.sheet);
    }
    // Those with macros or dialogs have no texts to translate, but can have the same strings.
    for part in package.parts() {
        let content_type = package.content_type(part);
        let is_sheet = ["macrosheet+xml", "dialogsheet+xml"]
            .iter()
            .any(|end| content_type.ends_with(end));
        if is_sheet && part.ends_with(".xml") {
            let xml = package.read(part)?.text;
            let sheet = Worksheet::read(&xml, Wanted::default());
            let sheet = sheet.map_err(|error| malformed(part, &xml, error))?;
            count_uses(&sheet, &mut uses);
            add_missing(&sheet);
        }
    }
    Ok(Used { uses, missing })
}

impl CellWriter<'_> {
    /// Changes the shared strings, whose elements are at `places`. Adds the cells that get
    /// another string to `numbers`, with the number of that, for each worksheet.
    fn shared(
        &self,
        places: &[u32],
        used: &Used,
        cells: &BTreeMap<u32, Vec<UnitCell>>,
        merge: &mut PartMerge<'_>,
        symbols: &mut Symbols,
        numbers: &mut [Vec<(u32, usize)>],
    ) -> std::result::Result<(), XmlError> {
        let text = merge.text;
        let mut strings = Strings::new(text, symbols)?;
        let Used { uses, missing } = used;
        let mut added = String::new();
        let mut count = 0;
        for (&string, cells) in cells {
            let string = string as usize;
            let (span, empty, variants) =
                strings.read(places[string], symbols, |tokens, start, symbols| {
                    let span = tokens.bytes(&(start..tokens.partner(start) + 1));
                    let empty = format!("<{}/>", tokens.full_name(start));
                    let variants = self.variants(tokens, start, cells, merge, symbols)?;
                    Ok((span, empty, variants))
                })?;
            let written = variants.iter().filter(|variant| variant.xml.is_some());
            let changed: usize = written.map(|variant| variant.cells.len()).sum();
            // Some cells can still have the old text.
            let mut is_free = changed >= uses[string] as usize;
            for variant in variants {
                let Some(xml) = variant.xml else {
                    continue;
                };
                if std::mem::take(&mut is_free) {
                    let edits = &mut merge.edits;
                    edits.replace(text, span.clone(), false, |output| output.push_str(&xml));
                    continue;
                }
                if !merge.edits.repeat(variant.copied.saturating_sub(ELEMENT)) {
                    // Then the changes are not written.
                    return Ok(());
                }
                // The cells with a string that is not there still have no text after this.
                while missing.contains(&(places.len() + count)) {
                    if !merge.edits.repeat(empty.len()) {
                        return Ok(());
                    }
                    added.push_str(&empty);
                    count += 1;
                }
                added.push_str(&xml);
                for cell in variant.cells {
                    numbers[cell.sheet as usize].push((cell.cell, places.len() + count));
                }
                count += 1;
            }
        }
        let Some(&last) = places.last().filter(|_| count > 0) else {
            return Ok(());
        };
        let end = strings.read(last, symbols, |tokens, start, _| {
            Ok(tokens.span(tokens.partner(start)).end)
        })?;
        merge.edits.replace(text, end..end, false, |output| {
            output.push_str(&added);
        });
        let root = root_at(text)?;
        if let Some((_, number)) = attribute_at(text, root, "uniqueCount")?
            && let Ok(number) = number.trim().parse::<usize>()
        {
            let number = number.saturating_add(count).to_string();
            set_attribute(text, root, "uniqueCount", &number, &mut merge.edits)?;
        }
        Ok(())
    }

    /// Changes the strings that belong to single cells.
    fn inline(
        &self,
        text: &str,
        cells: &[UnitCell],
        merge: &mut PartMerge<'_>,
        symbols: &mut Symbols,
    ) -> std::result::Result<(), XmlError> {
        if cells.is_empty() {
            return Ok(());
        }
        let mut strings = Strings::new(text, symbols)?;
        for cell in cells {
            let sheet = &self.contents[cell.sheet as usize].sheet;
            let CellText::Inline(at) = sheet.texts[cell.cell as usize] else {
                continue;
            };
            strings.read(at, symbols, |tokens, start, symbols| {
                let span = tokens.bytes(&(start..tokens.partner(start) + 1));
                for variant in self.variants(tokens, start, &[*cell], merge, symbols)? {
                    if let Some(xml) = variant.xml {
                        let edits = &mut merge.edits;
                        edits.replace(text, span.clone(), false, |output| output.push_str(&xml));
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    /// The different translations of the string in the element that starts at `start`.
    fn variants(
        &self,
        tokens: &Tokens<'_>,
        start: usize,
        cells: &[UnitCell],
        merge: &mut PartMerge<'_>,
        symbols: &mut Symbols,
    ) -> std::result::Result<Vec<Variant>, XmlError> {
        let Some(mut placed) = unit_of(tokens, start, "", symbols, self.rules)? else {
            return Ok(Vec::new());
        };
        let mut variants: Vec<Variant> = Vec::new();
        let mut known: HashMap<(&TextFragment<'_>, &str), usize> = HashMap::new();
        let mut copied = 0;
        for &cell in cells {
            let id = format!("{}-tu{}", self.id, cell.unit);
            let translated = self.translations.units.get(&id);
            let Some(target) = translated.and_then(|unit| unit.target.as_ref()) else {
                continue;
            };
            let mut report_issue = |kind| {
                let unit = ResourceId::named(id.as_str());
                merge.report.issues.push(MergeIssue { unit, kind });
            };
            let number = match self.headers.get(&place_of(self.contents, cell)) {
                None => "",
                Some(Header::Numbered(number)) => {
                    report_issue(IssueKind::NumberAdded);
                    number
                }
                Some(Header::Kept) => {
                    report_issue(IssueKind::NotWritten);
                    continue;
                }
            };
            if let Some(&variant) = known.get(&(target, number)) {
                let variant: &mut Variant = &mut variants[variant];
                // Cells can share a unit. Then all that have the string do.
                let last = variant.cells.last();
                if last.is_none_or(|last| last.unit != cell.unit) {
                    variant.issues.iter().cloned().for_each(report_issue);
                }
                variant.cells.push(cell);
                continue;
            }
            let known_as = (target, number);
            placed.unit.id = ResourceId::named(id.as_str());
            // The issues with the codes are reported already.
            let mut reported = MergeReport::default();
            let target = self.translations.target_of(&placed.unit, &mut reported);
            let Some((mut target, _)) = target else {
                continue;
            };
            target.text.to_mut().push_str(number);
            let before = merge.report.issues.len();
            let xml = merge.string(tokens, symbols, &placed, &target)?;
            let issues = merge.report.issues[before..].iter();
            let size = xml.as_ref().map_or(0, String::len);
            let size = size.saturating_sub(target.text.len());
            // The first one can take the place of the original.
            if !variants.is_empty() {
                copied += size.saturating_sub(ELEMENT);
            }
            if copied > merge.edits.room_to_repeat() {
                // Then the changes are not written.
                merge.edits.repeat(copied);
                break;
            }
            known.insert(known_as, variants.len());
            variants.push(Variant {
                copied: size,
                xml,
                issues: issues.map(|issue| issue.kind.clone()).collect(),
                cells: vec![cell],
            });
        }
        Ok(variants)
    }
}

/// Gives cells other strings, and changes the names in formulas.
fn change_sheet(
    text: &str,
    sheet: &Sheet,
    content: &Content,
    numbers: &[(u32, usize)],
    names: &Names,
    merge: &mut PartMerge<'_>,
) -> std::result::Result<(), XmlError> {
    let Some(notes) = &content.sheet.notes else {
        return Ok(());
    };
    for &(cell, number) in numbers {
        let value = notes.values[cell as usize] as usize;
        if let Some(value) = content_at(text, value) {
            merge.edits.replace(text, value, false, |output| {
                output.push_str(&number.to_string());
            });
        }
    }
    if names.is_empty() {
        return Ok(());
    }
    for &place in notes.references.iter().filter(|_| !names.sheets.is_empty()) {
        change_references(text, place as usize, names, merge)?;
    }
    for &formula in &notes.formulas {
        if merge.edits.room_to_repeat() == 0 {
            // Then the changes are not written.
            break;
        }
        let at = formula as usize;
        let Some(span) = content_at(text, at) else {
            continue;
        };
        let formula = characters(&text[span.clone()]).map_err(|error| (at, error))?;
        let old = formula.len();
        if let Some(formula) = names.rename(&formula, &sheet.name, None)
            && merge.edits.repeat(formula.len().saturating_sub(old))
        {
            merge.edits.replace(text, span, false, |output| {
                output.push_str(&escape_text(&formula));
            });
        }
    }
    Ok(())
}

/// Changes the names of sheets in the attributes of the element at a byte of a worksheet.
fn change_references(
    text: &str,
    at: usize,
    names: &Names,
    merge: &mut PartMerge<'_>,
) -> std::result::Result<(), XmlError> {
    let element = name_at(text, at)?;
    for (_, name, reference) in ATTRIBUTES.iter().filter(|(of, ..)| *of == element) {
        let Some((span, old)) = attribute_at(text, at, name)? else {
            continue;
        };
        if let Some(new) = names.rename_reference(&old, *reference)
            && merge.edits.repeat(new.len().saturating_sub(old.len()))
        {
            merge.edits.replace(text, span, false, |output| {
                output.push_str(&escape_attribute(&new));
            });
        }
    }
    Ok(())
}

/// Puts the first column of a worksheet to the right, or to the left.
fn change_views(
    text: &str,
    content: &Content,
    right_to_left: bool,
    merge: &mut PartMerge<'_>,
) -> std::result::Result<(), XmlError> {
    let Some(notes) = &content.sheet.notes else {
        return Ok(());
    };
    let value = if right_to_left { "1" } else { "0" };
    for &view in &notes.views {
        let view = view as usize;
        let old = attribute_at(text, view, "rightToLeft")?;
        let is_there = old.is_some_and(|(_, old)| matches!(&*old, "1" | "true" | "on"));
        if is_there != right_to_left {
            set_attribute(text, view, "rightToLeft", value, &mut merge.edits)?;
        }
    }
    let place = notes
        .list_of_views
        .filter(|_| notes.views.is_empty() && right_to_left);
    if let Some(place) = place.map(|place| place as usize) {
        let root = &text[root_at(text)? + 1..];
        let name = root.split(|c: char| c.is_whitespace() || c == '>').next();
        let prefix = name.and_then(|name| name.split_once(':'));
        let prefix = prefix.map_or(String::new(), |(prefix, _)| format!("{prefix}:"));
        let view = format!("<{prefix}sheetView rightToLeft=\"1\" workbookViewId=\"0\"/>");
        // There can be a list without any views.
        let (name, end) = element_at(text, place)?;
        let is_list = name == "sheetViews";
        if let Some(content) = content_at(text, place).filter(|_| is_list) {
            let start = content.start;
            merge
                .edits
                .replace(text, start..start, false, |output| output.push_str(&view));
            return Ok(());
        }
        let end = if is_list { end } else { place };
        merge.edits.replace(text, place..end, false, |output| {
            output.push_str(&format!("<{prefix}sheetViews>{view}</{prefix}sheetViews>"));
        });
    }
    Ok(())
}

/// Changes the names of the sheets, and those in the formulas that have names themselves. If
/// `has_results`, there are formulas whose results can be from the old texts.
fn change_workbook(
    package: &Package<'_>,
    names: &Names,
    sheet_names: &[(String, Option<String>)],
    has_results: bool,
) -> Result<Option<(String, Vec<u8>)>> {
    let has_new = sheet_names.iter().any(|(_, new)| new.is_some());
    if names.is_empty() && !has_new && !has_results {
        return Ok(None);
    }
    let mut sheets = Vec::new();
    let mut namespace = None;
    change(package, package.main_part(), |tokens, start, edits| {
        // An extension can have others with the same names.
        let own = *namespace.get_or_insert(tokens.namespace(start));
        match tokens.local(start) {
            _ if tokens.namespace(start) != own => return Ok(()),
            // These come before the names.
            "sheet" => {
                let name = tokens.attribute(start, Namespace::NONE, "name")?;
                let name = name.unwrap_or_default().into_owned();
                if let Some((_, Some(new))) = sheet_names.get(sheets.len()) {
                    set_attribute(
                        tokens.text(),
                        tokens.span(start).start,
                        "name",
                        &escape_attribute(new),
                        edits,
                    )?;
                }
                sheets.push(name);
                return Ok(());
            }
            "definedName" => {
                // The name can be for one of the sheets only.
                let sheet = tokens.attribute(start, Namespace::NONE, "localSheetId")?;
                let sheet = sheet.and_then(|sheet| sheets.get(sheet.trim().parse::<usize>().ok()?));
                let sheet = sheet.map_or("", String::as_str);
                return rename_formula(tokens, start, names, sheet, None, edits);
            }
            "workbook" if has_results => {}
            _ => return Ok(()),
        }
        let text = tokens.text();
        let settings = children(tokens, start).find(|&child| tokens.local(child) == "calcPr");
        if let Some(settings) = settings {
            let at = tokens.span(settings).start;
            return set_attribute(text, at, "fullCalcOnLoad", "1", edits);
        }
        // What comes before the settings.
        let before = [
            "sheets",
            "functionGroups",
            "externalReferences",
            "definedNames",
        ];
        let last = children(tokens, start).filter(|&child| before.contains(&tokens.local(child)));
        if let Some(last) = last.last() {
            let end = tokens.span(tokens.partner(last)).end;
            let prefix = tokens.prefix_with_colon(start);
            edits.replace(text, end..end, false, |output| {
                output.push_str(&format!("<{prefix}calcPr fullCalcOnLoad=\"1\"/>"));
            });
        }
        Ok(())
    })
}

/// Removes the reference to the list of all formulas, as it would be wrong. Excel makes a new one.
fn remove_order(package: &Package<'_>, changed: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    let name = relationships_part(package.main_part());
    let known = changed.iter().position(|(part, _)| *part == name);
    let part = match known {
        Some(known) => Part::from_bytes(&name, &changed[known].1)?,
        None if package.archive().find(&name).is_none() => return Ok(()),
        None => package.read(&name)?,
    };
    let text = &part.text;
    let mut edits = Edits::new(text);
    let tokens = Tokens::new(text, &mut Symbols::default());
    let tokens = tokens.map_err(|error| malformed(&name, text, error))?;
    let is_start = |&token: &usize| tokens.kind(token) == Kind::Start;
    for start in (0..tokens.len()).filter(is_start) {
        let kind = tokens.attribute(start, Namespace::NONE, "Type");
        let kind = kind.map_err(|error| malformed(&name, text, error))?;
        if kind.is_some_and(|kind| kind.ends_with("/calcChain")) {
            let span = tokens.bytes(&(start..tokens.partner(start) + 1));
            edits.replace(text, span, false, |_| {});
        }
    }
    drop(tokens);
    if let Some((name, content)) = edited(&name, part, edits)? {
        match known {
            Some(known) => changed[known].1 = content,
            None => changed.push((name, content)),
        }
    }
    Ok(())
}

/// Changes the direction of cells that do not take it from their text.
fn change_styles(package: &Package<'_>, right_to_left: bool) -> Result<Vec<(String, Vec<u8>)>> {
    const STYLES: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml";
    let (old, new) = if right_to_left {
        ("1", "2")
    } else {
        ("2", "1")
    };
    let parts = package.parts();
    let parts = parts.filter(|part| package.content_type(part) == STYLES && part.ends_with(".xml"));
    let changed = parts.map(|part| {
        change(package, part, |tokens, start, edits| {
            if tokens.local(start) != "alignment" {
                return Ok(());
            }
            let (text, at) = (tokens.text(), tokens.span(start).start);
            match attribute_at(text, at, "readingOrder")? {
                Some((_, order)) if order == old => {
                    set_attribute(text, at, "readingOrder", new, edits)
                }
                _ => Ok(()),
            }
        })
    });
    changed.filter_map(Result::transpose).collect()
}
