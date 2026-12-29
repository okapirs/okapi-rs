//! Excel documents.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use okapi_core::{CodeFinder, FilterError, Group, GroupMeta, ResourceId, TextFragment, TextUnit};

use crate::cell_styles::{CellStyles, StylePatterns};
use crate::codes::protect;
use crate::columns::{KnownCell, Pairs, ReplacedName, TargetRules, Targets};
use crate::document::{PartEvent, malformed, part_id};
use crate::document_properties;
use crate::excel_config::{ExcelConfig, SheetRules, WorksheetRules};
use crate::links;
use crate::metadata::{Metadata, RowMetadata};
use crate::package::{DocumentKind, Package, PackageError};
use crate::palette::Palette;
use crate::part::{self, is_whitespace};
use crate::ranges::{Area, CellReference, fold_case, in_areas};
use crate::revisions::refuse_unreviewed;
use crate::shared_formulas::SheetNames;
use crate::sheet_names::{self, sheets_in};
use crate::strings::{self, Rules, Strings};
use crate::symbols::{Namespace, Symbols};
use crate::tables::Tables;
use crate::tokens::Tokens;
use crate::worksheet::{CellText, Shown, Wanted, Worksheet, value_of};
use crate::xml::{XmlError, attribute, elements};

/// Okapi's filter for Excel documents (`okf_openxml`).
#[derive(Debug, Clone, Default)]
pub struct ExcelFilter {
    pub(crate) config: ExcelConfig,
    code_finder: Option<CodeFinder>,
    worksheets: WorksheetRules,
    styles: StylePatterns,
}

/// If the texts of the cells with their codes and the names of the worksheets are longer than
/// this in total, that is an error. Cells can share a string, so a small document could have
/// any amount of text.
pub(crate) const MAX_TEXT: usize = 1 << 30;

/// About as much as a code adds to a text.
const CODE: usize = 50;

/// A sheet as the workbook has it.
pub(crate) struct Sheet {
    pub part: String,
    pub name: String,
    /// What pivot tables call it.
    pub id: String,
    is_hidden: bool,
    /// Whether the options leave it out.
    is_unlisted: bool,
    /// Whether it has cells. A sheet can also be a chart alone, or for special purposes.
    is_worksheet: bool,
}

/// A worksheet with what is in it.
pub(crate) struct Content {
    pub sheet: Worksheet,
    /// Its XML, if there are texts in it, or if it is not that of the document.
    pub xml: Option<String>,
    pub is_changed: bool,
    /// For cells whose text is a translation so far, where the source text is.
    joined: HashMap<usize, CellText>,
    /// The cells that count as if they were not there.
    ignored: HashSet<usize>,
    /// The headers that changed, and whether formulas did.
    pub names: Vec<ReplacedName>,
    pub has_other_formulas: bool,
    /// For each cell, whether its text is left out.
    pub is_excluded: Vec<bool>,
    rules: SheetRules,
}

/// What a document has, apart from the strings that cells share.
pub(crate) struct Workbook {
    pub sheets: Vec<Sheet>,
    pub contents: Vec<Content>,
    /// The parts that belong to hidden sheets.
    hidden: HashSet<String>,
    styles: CellStyles,
    pub palette: Palette,
    /// Whether days are counted from 1904.
    is_1904: bool,
}

/// The cell that a unit is from, by the numbers of the worksheet and the cell in it, and the
/// number of the unit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct UnitCell {
    pub sheet: u32,
    pub cell: u32,
    pub unit: u32,
    /// The codes of the translation that the document has come after this number, those of the
    /// source before it.
    pub codes_of_source: u32,
}

type Result<T> = std::result::Result<T, PackageError>;

/// What a part other than a worksheet has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PartKind {
    Comments,
    /// A chart, a diagram or other shapes.
    Drawing,
    Properties,
    Links,
}

const WORKSHEET: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";

/// Nothing if `config` leaves out such parts.
fn kind_of(content_type: &str, config: &ExcelConfig) -> Option<PartKind> {
    let common = &config.common;
    let (kind, is_wanted) = match content_type.strip_prefix("application/vnd.openxmlformats-")? {
        "officedocument.spreadsheetml.comments+xml" => {
            (PartKind::Comments, common.translate_comments)
        }
        "officedocument.drawingml.chart+xml" => (PartKind::Drawing, true),
        "officedocument.drawing+xml" => (PartKind::Drawing, config.translate_drawings),
        "officedocument.drawingml.diagramData+xml" => {
            (PartKind::Drawing, config.translate_diagrams)
        }
        "package.core-properties+xml" => (PartKind::Properties, common.translate_properties),
        "package.relationships+xml" => (PartKind::Links, common.translate_link_addresses),
        _ => return None,
    };
    is_wanted.then_some(kind)
}

impl ExcelFilter {
    /// What Okapi writes for the type of a document of these.
    pub const MIME_TYPE: &str = "undefined";

    pub fn new() -> Self {
        Self::default()
    }

    /// The error is one in the patterns.
    pub fn with_config(config: ExcelConfig) -> std::result::Result<Self, FilterError> {
        let finder = CodeFinder::new(&config.common.code_finder_rules)?;
        Ok(Self {
            code_finder: Some(finder).filter(|finder| !finder.is_empty()),
            worksheets: WorksheetRules::new(&config)?,
            styles: StylePatterns::new(&config.cell_styles)?,
            config,
        })
    }

    /// Calls `sink` with the parts of a document and the text units in them.
    ///
    /// The first part is that with the strings of all worksheets, whether the document has it
    /// or not. All texts of cells are in it, in the order of the worksheets, their rows and
    /// columns, and in a [`Group`] for each worksheet and each row. The name of a unit is the
    /// place of its cell, such as `Sheet1!A1`, and its `span` is that of the string: in the part
    /// with the strings, which several cells can share, or in the worksheet, if the cell has a
    /// string of its own. The worksheets come last and have no texts.
    pub fn extract(
        &self,
        package: &Package<'_>,
        sink: &mut dyn FnMut(PartEvent<'_>),
    ) -> Result<()> {
        let mut symbols = Symbols::default();
        let strings = read_strings(package)?;
        let workbook = self.workbook(package, &strings, &mut symbols, false)?;
        sink(PartEvent::StartPart(&strings.part));
        let mut in_cells = |event: PartEvent<'_>, _: Option<UnitCell>| sink(event);
        self.cells(&strings, &workbook, &mut symbols, &mut in_cells)?;
        drop(strings);
        if self.config.translate_sheet_names {
            sink(PartEvent::StartPart(package.main_part()));
            sheet_names::extract(package, self.config.translate_hidden, &mut |unit| {
                sink(PartEvent::TextUnit(unit));
            })?;
        }
        for (name, kind) in self.other_parts(package, &workbook) {
            let xml = &package.read(name)?.text;
            let fail = |error| malformed(name, xml, error);
            if kind == PartKind::Properties {
                sink(PartEvent::StartPart(name));
                document_properties::extract(xml, &mut symbols, &mut |unit| {
                    sink(PartEvent::TextUnit(unit));
                })
                .map_err(fail)?;
                continue;
            }
            let id = &part_id(name);
            let tokens = Tokens::new(xml, &mut symbols).map_err(fail)?;
            if kind == PartKind::Links {
                if links::has_external(&tokens).map_err(fail)? {
                    sink(PartEvent::StartPart(name));
                    links::extract(&tokens, package.namespace(), id, &mut |placed| {
                        sink(PartEvent::TextUnit(placed.unit));
                    })
                    .map_err(fail)?;
                }
                continue;
            }
            sink(PartEvent::StartPart(name));
            let options = self.options(id, kind, &workbook.palette, false);
            part::read(&tokens, &mut symbols, options, &mut |units, _| {
                for placed in units {
                    sink(PartEvent::TextUnit(placed.unit));
                }
            })
            .map_err(fail)?;
        }
        for sheet in &workbook.sheets {
            sink(PartEvent::StartPart(&sheet.part));
        }
        Ok(())
    }

    /// How to read a part with comments or a drawing.
    pub(crate) fn options<'o>(
        &'o self,
        id: &'o str,
        kind: PartKind,
        palette: &'o Palette,
        is_merge: bool,
    ) -> part::Options<'o> {
        part::Options {
            id,
            styles: None,
            paragraph: match kind {
                PartKind::Comments => "text",
                _ => "p",
            },
            config: &self.config.common,
            is_east_asian: false,
            is_merge,
            finder: self.code_finder.as_ref(),
            palette: Some(palette),
            lists: None,
            kind: part::PartKind::Other,
            workbook: "",
        }
    }

    /// How to read the strings of cells.
    pub(crate) fn rules<'r>(&'r self, workbook: &'r Workbook, is_merge: bool) -> Rules<'r> {
        Rules {
            is_merge,
            ..self.common_rules(&workbook.palette)
        }
    }

    fn common_rules<'r>(&'r self, palette: &'r Palette) -> Rules<'r> {
        Rules {
            config: &self.config.common,
            palette,
            finder: self.code_finder.as_ref(),
            is_merge: false,
            keeps_codes: false,
        }
    }

    /// Reads all but the strings that cells share.
    pub(crate) fn workbook(
        &self,
        package: &Package<'_>,
        strings: &SharedStrings,
        symbols: &mut Symbols,
        is_merge: bool,
    ) -> Result<Workbook> {
        let config = &self.config;
        let mut sheets = all_sheets(package)?;
        if !config.common.accept_revisions {
            refuse_unreviewed(package)?;
        }
        if config.only_these_worksheets {
            for sheet in &mut sheets {
                sheet.is_unlisted = !self.worksheets.of(&sheet.name).is_listed;
            }
        }
        // Okapi translates cells in such worksheets if hidden ones are to be translated, but
        // nothing else in them.
        let is_hidden =
            |sheet: &Sheet| sheet.is_unlisted || (sheet.is_hidden && !config.translate_hidden);
        let hidden = hidden_parts(package, &sheets, is_hidden)?;
        sheets.retain(|sheet| sheet.is_worksheet);

        // Only cells with units of their own have metadata.
        let has_metadata = config.translate_copies && self.worksheets.have_metadata();
        let has_styles = !self.styles.is_empty() || !config.excluded_colors.is_empty();
        let wants_formats = has_metadata || has_styles;
        let (styles, palette) = match wants_formats || !config.common.excluded_colors.is_empty() {
            true => CellStyles::read(package, &self.styles, &config.excluded_colors)?,
            false => Default::default(),
        };
        let mut contents = Vec::with_capacity(sheets.len());
        let read = |part: &str, xml: &str, rules: &SheetRules, all_cells: bool| {
            let wanted = Wanted {
                notes: is_merge && !all_cells,
                sheet_names: config.translate_sheet_names,
                formats: wants_formats,
                metadata: Some(rules).filter(|rules| has_metadata && rules.has_metadata()),
                all_cells,
            };
            let sheet = Worksheet::read(xml, wanted);
            let mut sheet = sheet.map_err(|error| malformed(part, xml, error))?;
            if config.translate_hidden {
                (sheet.hidden_rows, sheet.hidden_columns) = Default::default();
            }
            sheet.hidden_rows = sheet.hidden_rows.with(&rules.left_out_rows);
            sheet.hidden_columns = sheet.hidden_columns.with(&rules.left_out_columns);
            Ok::<_, PackageError>(sheet)
        };
        let is_here = |text: &CellText| matches!(text, CellText::Inline(_) | CellText::Value(_));
        for Sheet { part, name, .. } in &sheets {
            let xml = package.read(part)?.text;
            let rules = self.worksheets.of(name);
            let has_pairs = !rules.pairs.is_empty();
            let sheet = read(part, &xml, &rules, has_pairs)?;
            contents.push(Content {
                xml: (has_pairs || sheet.texts.iter().any(is_here)).then_some(xml),
                is_changed: false,
                joined: HashMap::new(),
                ignored: HashSet::new(),
                names: Vec::new(),
                has_other_formulas: false,
                sheet,
                is_excluded: Vec::new(),
                rules,
            });
        }
        self.exclude(&sheets, &mut contents)?;
        let mut formats = FormatCheck::new(&styles, strings, symbols)?;
        let mut targets: Vec<Targets> = Vec::new();
        if contents
            .iter()
            .any(|content| !content.rules.pairs.is_empty())
        {
            let tables = match is_merge && !config.join_columns {
                true => Tables::read(package, &sheets)?,
                false => Tables::default(),
            };
            let rules = Rules {
                is_merge,
                ..self.common_rules(&palette)
            };
            let names: HashSet<String> =
                sheets.iter().map(|sheet| fold_case(&sheet.name)).collect();
            let mut reader = CellReader::new(strings, rules, symbols)?;
            reader.uses = uses(&contents, strings.places.len());
            for (number, (sheet, content)) in sheets.iter().zip(&mut contents).enumerate() {
                if content.rules.pairs.is_empty() {
                    targets.push(Targets::default());
                    continue;
                }
                let areas = match is_merge && !config.join_columns {
                    true => tables.areas(number),
                    false => Vec::new(),
                };
                let sheet_and_content = (sheet, &*content, &names);
                let mut found = self.align(
                    sheet_and_content,
                    &areas,
                    &mut formats,
                    &mut reader,
                    symbols,
                )?;
                content.is_changed = found.xml.is_some();
                if let Some(xml) = found.xml.take() {
                    content.xml = Some(xml);
                }
                content.names = std::mem::take(&mut found.names);
                content.has_other_formulas = found.has_other_formulas;
                let xml = content.xml.as_deref().unwrap_or_default();
                let sheet = read(&sheet.part, xml, &content.rules, false)?;
                let before = std::mem::replace(&mut content.sheet, sheet);
                content.sheet.keep_results(before);
                if !content.is_changed && !content.sheet.texts.iter().any(is_here) {
                    content.xml = None;
                }
                targets.push(found);
            }
            self.exclude(&sheets, &mut contents)?;
        }
        if has_styles {
            for (number, content) in contents.iter_mut().enumerate() {
                let Content {
                    sheet, is_excluded, ..
                } = content;
                let with_unit = targets.get(number).map(|targets| &targets.with_unit);
                let cells = sheet.formats.iter().zip(&sheet.texts).zip(&sheet.cells);
                for (((format, text), cell), is_excluded) in cells.zip(is_excluded) {
                    let is_wanted = with_unit.is_some_and(|cells| cells.contains(cell));
                    if !*is_excluded && !is_wanted {
                        *is_excluded = formats.excludes(*format, *text, symbols)?;
                    }
                }
            }
        }
        for (content, targets) in contents.iter_mut().zip(targets) {
            content.join(&targets);
        }
        Ok(Workbook {
            is_1904: has_metadata && counts_from_1904(package)?,
            sheets,
            contents,
            hidden,
            styles,
            palette,
        })
    }

    /// Gives the target columns of a worksheet their content. `names` are those of all worksheets.
    /// In `areas`, texts are names.
    fn align(
        &self,
        (sheet, content, names): (&Sheet, &Content, &HashSet<String>),
        areas: &[Area],
        formats: &mut FormatCheck<'_>,
        reader: &mut CellReader<'_>,
        symbols: &mut Symbols,
    ) -> Result<Targets> {
        let Content {
            sheet: worksheet,
            rules,
            ..
        } = content;
        let part = &sheet.part;
        let xml = content.xml.as_deref().unwrap_or_default();
        let is_name = in_areas(&worksheet.cells, areas, |area| *area, |_, _| true);
        let is_name = is_name.map_err(|message| malformed(part, "", (0, message)))?;
        let mut cells = HashMap::new();
        let columns = rules.pairs.iter();
        let columns: HashSet<u32> = columns.flat_map(|&(from, to)| [from, to]).collect();
        for (index, cell) in worksheet.cells.iter().enumerate() {
            if !columns.contains(&cell.column) {
                continue;
            }
            let text = worksheet.texts[index];
            let format = worksheet.formats.get(index);
            let known = KnownCell {
                text,
                is_left_out: content.is_excluded[index],
                is_left_out_by_format: match format {
                    Some(format) => formats.excludes(*format, text, symbols)?,
                    None => false,
                },
                is_name: is_name[index],
            };
            cells.insert(*cell, known);
        }
        let is_hidden = (sheet.is_hidden || sheet.is_unlisted) && !self.config.translate_hidden;
        let is_left_out = |cell: CellReference| {
            let Worksheet {
                hidden_rows,
                hidden_columns,
                ..
            } = worksheet;
            is_hidden || worksheet.is_covered(cell, hidden_rows, hidden_columns)
        };
        let is_row_left_out = |cell: CellReference| {
            let last = worksheet.area_of(cell).last;
            worksheet.hidden_rows.overlap(cell.row, last.row)
        };
        let pairs = Pairs {
            part,
            names: SheetNames {
                own: &fold_case(&sheet.name),
                all: names,
            },
            xml,
            columns: &rules.pairs,
            rules: TargetRules {
                are_joined: self.config.join_columns,
                keep_formats: self.config.keep_target_formats,
                use_source_formats: self.config.use_source_formats,
                has_units: self.config.translate_copies,
            },
            cells,
            is_left_out: &is_left_out,
            gives_group: match reader.rules.is_merge {
                true => &|_| false,
                false => &|first| !is_hidden && !is_row_left_out(first),
            },
        };
        let mut inline = Strings::new(xml, symbols).map_err(|error| malformed(part, xml, error))?;
        pairs.align(&mut |text| match text {
            CellText::Shared(string) => reader.whole_text(string, symbols),
            CellText::Inline(at) => {
                let text = inline.text(at, symbols);
                let text = text.map_err(|error| malformed(part, xml, error))?;
                Ok(Some(text.into()))
            }
            _ => Ok(None),
        })
    }

    /// Notes which cells are left out because of their place.
    fn exclude(&self, sheets: &[Sheet], contents: &mut [Content]) -> Result<()> {
        let is_hidden =
            |sheet: &Sheet| (sheet.is_hidden || sheet.is_unlisted) && !self.config.translate_hidden;
        // The cells that array formulas in visible worksheets show, by the names of the
        // worksheets that they are in.
        let mut shown: HashMap<&str, Vec<Shown<'_>>> = HashMap::new();
        for (sheet, content) in sheets.iter().zip(&*contents) {
            let by = &content.sheet;
            for area in by.shows.iter().filter(|_| !is_hidden(sheet)) {
                let shown = shown.entry(&area.sheet).or_default();
                shown.push(Shown { area, by });
            }
        }
        let mut excluded = Vec::with_capacity(sheets.len());
        for (sheet, content) in sheets.iter().zip(&*contents) {
            let shown = shown.get(&*fold_case(&sheet.name));
            let shown = shown.filter(|_| !sheet.is_unlisted);
            let shown = shown.map_or(&[][..], Vec::as_slice);
            let cells = content
                .sheet
                .excluded(shown, is_hidden(sheet), &content.rules);
            excluded.push(cells.map_err(|message| malformed(&sheet.part, "", (0, message)))?);
        }
        for (content, is_excluded) in contents.iter_mut().zip(excluded) {
            content.is_excluded = is_excluded;
        }
        Ok(())
    }

    /// The parts with texts that are not in cells, apart from those that are hidden.
    pub(crate) fn other_parts<'p>(
        &self,
        package: &'p Package<'_>,
        workbook: &Workbook,
    ) -> Vec<(&'p str, PartKind)> {
        let names = package.parts();
        let names = names.filter(|name| !workbook.hidden.contains(*name));
        let parts = names.filter_map(|name| {
            let kind = kind_of(package.content_type(name), &self.config)?;
            let extension = match kind {
                PartKind::Links => ".rels",
                _ => ".xml",
            };
            name.ends_with(extension).then_some((name, kind))
        });
        parts.collect()
    }

    /// Calls `sink` with the texts of all cells.
    ///
    /// If cells that share a string have one unit for all of them, that is for the first one
    /// that is not left out.
    pub(crate) fn cells(
        &self,
        strings: &SharedStrings,
        workbook: &Workbook,
        symbols: &mut Symbols,
        sink: &mut dyn FnMut(PartEvent<'_>, Option<UnitCell>),
    ) -> Result<()> {
        let SharedStrings { part, places, .. } = strings;
        let Workbook {
            sheets, contents, ..
        } = workbook;
        let has_groups = self.config.translate_copies;
        let mut reader = CellReader::new(strings, self.rules(workbook, false), symbols)?;
        if has_groups {
            // Otherwise each of them is read once.
            reader.uses = uses(contents, places.len());
        }
        let id = part_id(part);
        let worksheets = part_id("worksheets");
        let mut is_done = vec![false; if has_groups { 0 } else { places.len() }];
        let mut number = 0;
        let mut size = 0;
        let used = (0..).zip(sheets.iter().zip(contents));
        let used = used.filter(|(_, (_, content))| {
            // Those that are ignored are among them.
            content.sheet.cells.len() > content.ignored.len()
        });
        for (
            index,
            (
                sheet,
                (
                    Sheet {
                        part: own, name, ..
                    },
                    content,
                ),
            ),
        ) in used.enumerate()
        {
            let start_group =
                |id: &str, number: usize, name: String, meta: Option<Box<GroupMeta>>| {
                    PartEvent::StartGroup(Group {
                        id: ResourceId::named(format!("{id}-sg{number}")),
                        name: Some(name.into()),
                        meta,
                    })
                };
            let too_much = || too_much_text(own);
            let rows = part_id(&format!("{name}rows"));
            let mut has_strings = false;
            let mut inline = match &content.xml {
                Some(xml) => {
                    let strings = Strings::new(xml, symbols);
                    Some((strings.map_err(|error| malformed(own, xml, error))?, &**xml))
                }
                None => None,
            };
            let has_metadata = has_groups && content.rules.has_metadata();
            let mut metadata = Metadata::new(&content.rules);
            let Worksheet { cells, texts, .. } = &content.sheet;
            let mut start = 0;
            // The number of a row is that among those with cells for texts. A group without
            // strings counts, but is not there.
            let cells_of_rows = cells.chunk_by(|cell, next| cell.row == next.row);
            let mut row_number = 0;
            for row in cells_of_rows {
                let places_in_row = start..start + row.len();
                start = places_in_row.end;
                if places_in_row
                    .clone()
                    .all(|place| content.ignored.contains(&place))
                {
                    continue;
                }
                row_number += 1;
                let row = row[0].row;
                let mut of_row = RowMetadata::default();
                if has_metadata && !content.rules.excluded_rows.contains(row) {
                    for place in places_in_row.clone() {
                        let area = content.sheet.area_of(cells[place]);
                        if !content.rules.is_about_others(area) {
                            continue;
                        }
                        let is_string = !matches!(texts[place], CellText::Value(_));
                        let text = match (texts[place], &mut inline) {
                            (CellText::Shared(string), _) => reader.text(string, symbols)?,
                            (CellText::Inline(at), Some((strings, xml))) => {
                                let text = strings.text(at, symbols);
                                Some(text.map_err(|error| malformed(own, xml, error))?)
                            }
                            (CellText::Value(at), Some((_, xml))) => {
                                let value = value_of(xml, at);
                                let value = value.map_err(|error| malformed(own, xml, error))?;
                                let format = content.sheet.formats.get(place);
                                value.map(|(kind, value)| {
                                    workbook.shown_as(&kind, value, format.copied()).into()
                                })
                            }
                            _ => None,
                        };
                        if let Some(text) = text {
                            metadata.add(&mut of_row, area, &text, is_string);
                        }
                        if size + metadata.size > MAX_TEXT {
                            return Err(too_much());
                        }
                    }
                }
                let mut has_group = false;
                for place in places_in_row {
                    let (cell, text) = (cells[place], texts[place]);
                    let is_missing = matches!(text, CellText::Missing);
                    let gives_group = !is_missing || content.rules.excluded_rows.contains(row);
                    let is_ignored = content.ignored.contains(&place);
                    if matches!(text, CellText::Value(_)) || !gives_group || is_ignored {
                        continue;
                    }
                    if has_groups && !has_strings {
                        let name = name.clone();
                        sink(start_group(&worksheets, index + 1, name, None), None);
                        has_strings = true;
                    }
                    if has_groups && !has_group {
                        let context = of_row.take_context(self.config.metadata_as_notes);
                        let group = start_group(&rows, row_number, row.to_string(), context);
                        sink(group, None);
                        has_group = true;
                    }
                    if content.is_excluded[place] {
                        continue;
                    }
                    if let CellText::Shared(string) = text
                        && let Some(is_done) = is_done.get_mut(string as usize)
                        && std::mem::replace(is_done, true)
                    {
                        continue;
                    }
                    let id = format!("{id}-tu{}", number + 1);
                    let source = content.joined.get(&place).copied();
                    let mut codes_of_source = 0;
                    let unit = match (text, &mut inline) {
                        _ if source.is_some() => {
                            let inline = inline.as_mut().map(|(strings, xml)| (strings, *xml));
                            let texts = (source.unwrap_or(text), text);
                            let joined = reader.joined(texts, (own, inline), &id, symbols)?;
                            joined.map(|(unit, last_code)| {
                                codes_of_source = last_code;
                                unit
                            })
                        }
                        (CellText::Shared(string), _) => reader.unit(string, id, symbols)?,
                        (CellText::Inline(at), Some((strings, xml))) => {
                            let unit = strings.unit(at, &id, symbols, reader.rules);
                            unit.map_err(|error| malformed(own, xml, error))?
                        }
                        _ => None,
                    };
                    let Some(mut unit) = unit else {
                        continue;
                    };
                    number += 1;
                    // Then all of it is hidden.
                    let is_empty = unit.source.text.is_empty() && unit.source.codes.is_empty();
                    if is_empty && unit.target.is_none() {
                        continue;
                    }
                    // A merged cell can go on after the rows that are left out. Like Okapi, this
                    // has no limits for it if each cell has a unit.
                    if !has_groups || !content.rules.excluded_rows.contains(row) {
                        unit.meta = metadata.of_unit(&of_row, cell);
                    }
                    size += name.len();
                    for text in [Some(&unit.source), unit.target.as_ref()] {
                        let Some(TextFragment { text, codes }) = text else {
                            continue;
                        };
                        let codes = codes.iter().map(|code| code.data.len() + CODE);
                        size += text.len() + codes.sum::<usize>();
                    }
                    if size + metadata.size > MAX_TEXT {
                        return Err(too_much());
                    }
                    unit.name = Some(format!("{name}!{cell}").into());
                    let place = UnitCell {
                        sheet,
                        cell: place as u32,
                        unit: number,
                        codes_of_source,
                    };
                    sink(PartEvent::TextUnit(unit), Some(place));
                }
                if has_group {
                    sink(PartEvent::EndGroup, None);
                }
            }
            if has_strings {
                sink(PartEvent::EndGroup, None);
            }
            size += metadata.size;
        }
        Ok(())
    }
}

pub(crate) fn too_much_text(part: &str) -> PackageError {
    malformed(part, "", (0, "the cells have too much text".to_owned()))
}

/// Reads the strings that cells share, and keeps those that are needed again.
struct CellReader<'s> {
    strings: &'s SharedStrings,
    shared: Strings<'s>,
    rules: Rules<'s>,
    /// How many cells have each of them.
    uses: Vec<u32>,
    units: HashMap<u32, Option<TextUnit<'s>>>,
    texts: HashMap<u32, Option<Cow<'s, str>>>,
    whole_texts: HashMap<u32, Rc<str>>,
    /// Those of joined units, with and without the codes for runs.
    joined_texts: HashMap<(u32, bool), Option<Rc<JoinedText>>>,
}

impl<'s> CellReader<'s> {
    fn new(strings: &'s SharedStrings, rules: Rules<'s>, symbols: &mut Symbols) -> Result<Self> {
        let shared = Strings::new(&strings.xml, symbols);
        Ok(Self {
            strings,
            shared: shared.map_err(|error| malformed(&strings.part, &strings.xml, error))?,
            rules,
            uses: Vec::new(),
            units: HashMap::new(),
            texts: HashMap::new(),
            whole_texts: HashMap::new(),
            joined_texts: HashMap::new(),
        })
    }

    /// Where a string is. Excel does not open a file where one is missing.
    fn place(&self, string: u32) -> Option<u32> {
        self.strings.places.get(string as usize).copied()
    }

    fn is_needed_again(&self, string: u32) -> bool {
        self.uses.get(string as usize).is_some_and(|uses| *uses > 1)
    }

    fn unit(
        &mut self,
        string: u32,
        id: String,
        symbols: &mut Symbols,
    ) -> Result<Option<TextUnit<'s>>> {
        let Some(place) = self.place(string) else {
            return Ok(None);
        };
        if let Some(unit) = self.units.get(&string) {
            let mut unit = unit.clone();
            if let Some(unit) = &mut unit {
                unit.id = ResourceId::named(id);
            }
            return Ok(unit);
        }
        let SharedStrings { part, xml, .. } = self.strings;
        let unit = self.shared.unit(place, &id, symbols, self.rules);
        let unit = unit.map_err(|error| malformed(part, xml, error))?;
        if self.is_needed_again(string) {
            self.units.insert(string, unit.clone());
        }
        Ok(unit)
    }

    /// The whole text of a string, or nothing if it is missing.
    fn whole_text(&mut self, string: u32, symbols: &mut Symbols) -> Result<Option<Rc<str>>> {
        let Some(place) = self.place(string) else {
            return Ok(None);
        };
        if let Some(text) = self.whole_texts.get(&string) {
            return Ok(Some(text.clone()));
        }
        let SharedStrings { part, xml, .. } = self.strings;
        let text = self.shared.text(place, symbols);
        let text: Rc<str> = text.map_err(|error| malformed(part, xml, error))?.into();
        if self.is_needed_again(string) {
            self.whole_texts.insert(string, text.clone());
        }
        Ok(Some(text))
    }

    /// A text of a joined unit, with the codes for its runs or, if it `is_plain`, without them.
    fn joined_text(
        &mut self,
        text: CellText,
        is_plain: bool,
        (own, inline): (&str, &mut Option<(&mut Strings<'_>, &str)>),
        symbols: &mut Symbols,
    ) -> Result<Option<Rc<JoinedText>>> {
        let string = match (text, inline) {
            (CellText::Shared(string), _) => string,
            (CellText::Inline(at), Some((strings, xml))) => {
                let text = JoinedText::read(strings, at, is_plain, self.rules, symbols);
                let text = text.map_err(|error| malformed(own, xml, error))?;
                return Ok(text.map(Rc::new));
            }
            _ => return Ok(None),
        };
        let Some(place) = self.place(string) else {
            return Ok(None);
        };
        if let Some(text) = self.joined_texts.get(&(string, is_plain)) {
            return Ok(text.clone());
        }
        let SharedStrings { part, xml, .. } = self.strings;
        let text = JoinedText::read(&mut self.shared, place, is_plain, self.rules, symbols);
        let text = text.map_err(|error| malformed(part, xml, error))?;
        let text = text.map(Rc::new);
        if self.is_needed_again(string) {
            self.joined_texts.insert((string, is_plain), text.clone());
        }
        Ok(text)
    }

    /// The unit for the first text, with the second one as its translation. The part `own` can
    /// have both of them. Says as well after which number the codes of the translation come.
    fn joined(
        &mut self,
        (source, target): (CellText, CellText),
        (own, mut inline): (&str, Option<(&mut Strings<'_>, &str)>),
        id: &str,
        symbols: &mut Symbols,
    ) -> Result<Option<(TextUnit<'static>, u32)>> {
        let target = self.joined_text(target, false, (own, &mut inline), symbols)?;
        let Some(target) = target else {
            return Ok(None);
        };
        // Without formatting in the translation, that of the source does not matter.
        let is_plain = !target.has_runs;
        let source = self.joined_text(source, is_plain, (own, &mut inline), symbols)?;
        if source.is_none() && is_plain {
            // Like Okapi, this has the translation of nothing only if it has formatting.
            return Ok(None);
        }
        let finder = self.rules.finder;
        // What the finder finds in the source does not count, even if it takes other codes in.
        // Without codes for runs, those that it finds in the translation start with the first
        // number.
        let codes = source.iter().flat_map(|source| &source.text.codes);
        let last_code = codes.map(|code| code.id).max();
        let last_code = last_code.filter(|_| !target.text.codes.is_empty());
        let last_code = last_code.unwrap_or(0);
        let source = source.map(|source| source.after(0, finder));
        let unit = TextUnit {
            target: Some(target.after(last_code, finder)),
            ..TextUnit::new(ResourceId::named(id), source.unwrap_or_default(), 0..0)
        };
        Ok(Some((unit, last_code)))
    }

    /// The whole text of a string, or nothing if it is blank.
    fn text(&mut self, string: u32, symbols: &mut Symbols) -> Result<Option<Cow<'s, str>>> {
        let Some(place) = self.place(string) else {
            return Ok(None);
        };
        if let Some(text) = self.texts.get(&string) {
            return Ok(text.clone());
        }
        let SharedStrings { part, xml, .. } = self.strings;
        let text = self.shared.text(place, symbols);
        let text = text.map_err(|error| malformed(part, xml, error))?;
        let text = Some(text).filter(|text| !text.chars().all(is_whitespace));
        if self.is_needed_again(string) {
            self.texts.insert(string, text.clone());
        }
        Ok(text)
    }
}

/// The text of a cell for a unit that has two of them.
struct JoinedText {
    text: TextFragment<'static>,
    has_runs: bool,
}

impl JoinedText {
    /// Reads a string, or returns nothing if it is empty.
    fn read(
        strings: &mut Strings<'_>,
        at: u32,
        is_plain: bool,
        rules: Rules<'_>,
        symbols: &mut Symbols,
    ) -> std::result::Result<Option<Self>, XmlError> {
        let has_runs = strings.has_runs(at, symbols)?;
        let text = if is_plain {
            let text = TextFragment::plain(strings.text(at, symbols)?);
            Some(text.into_owned()).filter(|text| !text.is_empty())
        } else {
            let rules = Rules {
                finder: None,
                keeps_codes: true,
                ..rules
            };
            let unit = strings.unit(at, "", symbols, rules)?;
            unit.map(|unit| unit.source.into_owned())
        };
        Ok(text.map(|text| Self { text, has_runs }))
    }

    /// The text with its codes after the number `last`, and with those for what `finder` finds.
    fn after(&self, last: u32, finder: Option<&CodeFinder>) -> TextFragment<'static> {
        let mut text = self.text.clone();
        for code in text.codes.iter_mut().filter(|_| last > 0) {
            let id = code.id.saturating_add(last);
            // The number is in the text of the code too: `<run1>`.
            let data = code.data.replacen(&code.id.to_string(), &id.to_string(), 1);
            (code.id, code.data) = (id, data.into());
        }
        let protected = finder.and_then(|finder| protect(finder, &text));
        protected.map_or(text, |(text, _)| text)
    }
}

impl Workbook {
    /// The value of a cell without a string as Okapi writes it.
    fn shown_as(&self, kind: &str, value: String, format: Option<u32>) -> String {
        match kind {
            "b" => (value == "1" || value == "true").to_string(),
            "e" => String::new(),
            "" | "n" => {
                let date = format.and_then(|format| self.styles.get(format).date);
                let date = date.and_then(|date| date.write(&value, self.is_1904));
                date.unwrap_or(value)
            }
            _ => value,
        }
    }
}

impl Content {
    /// Notes what became of the target columns.
    fn join(&mut self, targets: &Targets) {
        let cells = self.sheet.cells.iter().zip(&mut self.is_excluded);
        for (index, (cell, is_excluded)) in cells.enumerate() {
            let is_ignored = targets.ignored.contains(cell);
            *is_excluded |= is_ignored || targets.without_unit.contains(cell);
            if is_ignored {
                self.ignored.insert(index);
            }
        }
        if targets.joined.is_empty() {
            return;
        }
        let cells = self.sheet.cells.iter().zip(&self.sheet.texts);
        let texts: HashMap<_, _> = cells.collect();
        for (index, cell) in self.sheet.cells.iter().enumerate() {
            let source = targets.joined.get(cell);
            if let Some(text) = source.and_then(|source| texts.get(source)) {
                self.joined.insert(index, **text);
            }
        }
    }
}

/// Finds the cells that are left out because of their styles and colors.
struct FormatCheck<'s> {
    styles: &'s CellStyles,
    strings: &'s SharedStrings,
    shared: Strings<'s>,
    /// For each string that matters, whether it has runs.
    has_runs: HashMap<u32, bool>,
}

impl<'s> FormatCheck<'s> {
    fn new(
        styles: &'s CellStyles,
        strings: &'s SharedStrings,
        symbols: &mut Symbols,
    ) -> Result<Self> {
        let shared = Strings::new(&strings.xml, symbols);
        Ok(Self {
            styles,
            strings,
            shared: shared.map_err(|error| malformed(&strings.part, &strings.xml, error))?,
            has_runs: HashMap::new(),
        })
    }

    /// Whether a cell with the format of this number and a text is left out.
    fn excludes(&mut self, format: u32, text: CellText, symbols: &mut Symbols) -> Result<bool> {
        let format = self.styles.get(format);
        if format.is_excluded || !format.is_text_excluded {
            return Ok(format.is_excluded);
        }
        // Text in runs has colors of its own.
        let SharedStrings { part, xml, places } = self.strings;
        let string = match text {
            CellText::Shared(string) => string,
            CellText::Inline(_) => return Ok(false),
            CellText::Missing | CellText::Value(_) => return Ok(true),
        };
        let Some(&place) = places.get(string as usize) else {
            return Ok(false);
        };
        if let Some(has_runs) = self.has_runs.get(&string) {
            return Ok(!has_runs);
        }
        let has_runs = self.shared.has_runs(place, symbols);
        let has_runs = has_runs.map_err(|error| malformed(part, xml, error))?;
        self.has_runs.insert(string, has_runs);
        Ok(!has_runs)
    }
}

/// Whether the days in a workbook are counted from 1904, as older versions for the Mac do.
fn counts_from_1904(package: &Package<'_>) -> Result<bool> {
    let main = package.main_part();
    let xml = package.read(main)?.text;
    let mut is_1904 = false;
    elements(&xml, |tag| {
        if tag.local_name().as_ref() == b"workbookPr" {
            let value = attribute(tag, "date1904")?;
            is_1904 = matches!(value.as_deref(), Some("1" | "true" | "on"));
        }
        Ok(())
    })
    .map_err(|error| malformed(main, &xml, error))?;
    Ok(is_1904)
}

/// How many cells have each of the shared strings.
pub(crate) fn uses(contents: &[Content], strings: usize) -> Vec<u32> {
    let mut uses = vec![0; strings];
    for content in contents {
        count_uses(&content.sheet, &mut uses);
    }
    uses
}

pub(crate) fn count_uses(sheet: &Worksheet, uses: &mut [u32]) {
    for text in &sheet.texts {
        if let CellText::Shared(string) = text
            && let Some(uses) = uses.get_mut(*string as usize)
        {
            *uses += 1;
        }
    }
}

/// The strings that cells can share.
pub(crate) struct SharedStrings {
    pub part: String,
    pub xml: String,
    /// Where each of them starts.
    pub places: Vec<u32>,
}

/// Reads the part with the strings, which does not have to be there.
pub(crate) fn read_strings(package: &Package<'_>) -> Result<SharedStrings> {
    let main = package.main_part();
    let relationships = package.relationships(main)?;
    let mut strings = relationships.of_type(package.namespace(), "/sharedStrings");
    let part = match strings.next() {
        Some(strings) => strings.target.clone(),
        None => match main.rsplit_once('/') {
            Some((directory, _)) => format!("{directory}/sharedStrings.xml"),
            None => "sharedStrings.xml".to_owned(),
        },
    };
    let xml = match package.archive().find(&part) {
        Some(_) => package.read(&part)?.text,
        None => "<sst/>".to_owned(),
    };
    let places = strings::places(&xml).map_err(|error| malformed(&part, &xml, error))?;
    Ok(SharedStrings { part, xml, places })
}

/// The sheets of a workbook.
fn all_sheets(package: &Package<'_>) -> Result<Vec<Sheet>> {
    if package.kind() != DocumentKind::Excel {
        let content_type = package.content_type(package.main_part());
        return Err(PackageError::UnknownKind(content_type.to_owned()));
    }
    let main = package.main_part();
    let relationships = package.relationships(main)?;
    let targets = relationships.iter().rev();
    let targets: HashMap<_, _> = targets
        .map(|relationship| (relationship.id.as_str(), relationship.target.as_str()))
        .collect();
    let xml = package.read(main)?.text;
    let mut sheets: Vec<Sheet> = Vec::new();
    let mut known: HashMap<&str, usize> = HashMap::new();
    let mut symbols = Symbols::default();
    let of_relationships = symbols.namespace(package.namespace());
    let mut read = |tokens: &Tokens<'_>, tag: usize| {
        let fail = |message: &str| (tokens.span(tag).start, message.to_owned());
        let mut id = tokens.attribute(tag, of_relationships, "id")?;
        if id.is_none() {
            // It can be in the namespace of the other kind of documents, strict ones or not.
            for attribute in tokens.attributes(tag) {
                let attribute = attribute?;
                if attribute.namespace != Namespace::NONE && attribute.local == "id" {
                    id = tokens.attribute(tag, attribute.namespace, "id")?;
                    break;
                }
            }
        }
        let target = id.and_then(|id| targets.get(&*id).copied());
        let target = target.ok_or_else(|| fail("a <sheet> refers to no part"))?;
        let name = tokens.attribute(tag, Namespace::NONE, "name")?;
        let name = name
            .ok_or_else(|| fail("a <sheet> has no name"))?
            .into_owned();
        let state = tokens.attribute(tag, Namespace::NONE, "state")?;
        let id = tokens.attribute(tag, Namespace::NONE, "sheetId")?;
        let id = id.unwrap_or_default().into_owned();
        let is_hidden = state.as_deref() == Some("hidden");
        // A part counts once, with its last name.
        match known.get(target) {
            Some(&sheet) => {
                sheets[sheet].name = name;
                sheets[sheet].is_hidden |= is_hidden;
            }
            None => {
                known.insert(target, sheets.len());
                sheets.push(Sheet {
                    part: target.to_owned(),
                    name,
                    id,
                    is_hidden,
                    is_unlisted: false,
                    is_worksheet: package.content_type(target) == WORKSHEET
                        && target.ends_with(".xml"),
                });
            }
        }
        Ok(())
    };
    let tokens = Tokens::new(&xml, &mut symbols).map_err(|error| malformed(main, &xml, error))?;
    for tag in sheets_in(&tokens) {
        read(&tokens, tag).map_err(|error| malformed(main, &xml, error))?;
    }
    Ok(sheets)
}

/// The comments, drawings, charts and diagrams of hidden sheets.
fn hidden_parts(
    package: &Package<'_>,
    sheets: &[Sheet],
    is_hidden: impl Fn(&Sheet) -> bool,
) -> Result<HashSet<String>> {
    // If several have the same one, the last counts.
    let mut parts = HashMap::new();
    // Those in each drawing.
    let mut drawings: HashMap<String, Vec<String>> = HashMap::new();
    for sheet in sheets {
        let is_hidden = is_hidden(sheet);
        for relationship in package.relationships(&sheet.part)?.iter() {
            match relationship.kind.strip_prefix(package.namespace()) {
                Some("/comments") => {
                    parts.insert(relationship.target.clone(), is_hidden);
                }
                Some("/drawing") => {
                    let drawing = &relationship.target;
                    if !drawings.contains_key(drawing) {
                        let found = package.relationships(drawing)?;
                        let found = ["/chart", "/diagramData"]
                            .iter()
                            .flat_map(|kind| found.of_type(package.namespace(), kind));
                        let found = found.map(|part| part.target.clone()).collect();
                        drawings.insert(drawing.clone(), found);
                    }
                    parts.insert(drawing.clone(), is_hidden);
                    for part in &drawings[drawing] {
                        parts.insert(part.clone(), is_hidden);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(parts
        .into_iter()
        .filter_map(|(part, is_hidden)| is_hidden.then_some(part))
        .collect())
}
