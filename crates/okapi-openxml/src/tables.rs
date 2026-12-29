//! Tables and pivot tables, which have the texts of some cells as names.
//!
//! The names of the columns of a table are those in its headers. If only the cells changed,
//! Excel would call the document broken, and a pivot table would lose its fields when it is
//! refreshed.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use okapi_core::Edits;
use quick_xml::events::BytesStart;

use crate::document::{edited, malformed};
use crate::excel::Sheet;
use crate::formulas::{Names, PivotNames, Renames, key};
use crate::merge::{escape_attribute, escape_text};
use crate::package::{Package, PackageError};
use crate::parser::characters_in;
use crate::ranges::{Area, CellReference};
use crate::symbols::{Namespace, Symbols};
use crate::tokens::{Kind, Tokens};
use crate::xml::{XmlError, attribute, elements, required};

type Result<T> = std::result::Result<T, PackageError>;

/// The number of a worksheet, and the row and column of a cell.
pub(crate) type CellPlace = (usize, u32, u32);

/// The texts of cells and their translations.
pub(crate) type CellTexts = BTreeMap<CellPlace, (String, String)>;

struct Table {
    part: String,
    sheet: usize,
    id: String,
    name: String,
    area: Area,
    has_header: bool,
    has_totals: bool,
    /// Their identifiers and names.
    columns: Vec<(String, String)>,
}

struct Pivot {
    part: String,
    sheet: usize,
    /// The key of its name.
    name: String,
    area: Area,
    cache: Option<usize>,
    /// The names of the fields with values.
    data: Vec<String>,
}

/// The data behind pivot tables.
struct Cache {
    part: String,
    source: Source,
    fields: Vec<String>,
    /// Whether a field is computed from others, by their names.
    has_formula: bool,
}

enum Source {
    /// The key of the name of a table.
    Table(String),
    /// The key of the name of a worksheet, and its cells.
    Cells(String, Area),
    Other,
}

/// All tables of a workbook.
#[derive(Default)]
pub(crate) struct Tables {
    /// The names of the worksheets, and their identifiers.
    sheets: Vec<String>,
    ids: Vec<String>,
    tables: Vec<Table>,
    pivots: Vec<Pivot>,
    caches: Vec<Cache>,
}

/// What happens to the translation of a header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Header {
    /// It gets this at its end.
    Numbered(String),
    /// It is not written.
    Kept,
}

/// The new names in all tables.
#[derive(Default)]
pub(crate) struct NewNames {
    pub names: Names,
    /// The headers that cannot be as in the translation.
    pub headers: HashMap<CellPlace, Header>,
    /// For each table, those of its columns.
    columns: Vec<Vec<Option<String>>>,
    /// For each table, the texts in its last row, by columns.
    totals: Vec<Vec<Option<String>>>,
    /// By the keys of the old ones, for each cache and each pivot table.
    fields: Vec<Rc<Renames>>,
    data: Vec<Renames>,
}

/// So many texts are compared with the fields of all caches at most, and so many with those of
/// all pivot tables. No document that is in use comes near.
const MAX_COMPARISONS: usize = 20_000_000;

/// Excel allows 255 characters in the name of a column. A number can still be added to these.
const MAX_NAME: usize = 250;

fn can_be_name(text: &str) -> bool {
    !text.trim().is_empty() && text.encode_utf16().count() <= MAX_NAME
}

impl Tables {
    pub fn read(package: &Package<'_>, sheets: &[Sheet]) -> Result<Self> {
        let mut found = Self::default();
        let mut caches = HashMap::new();
        let mut known = HashSet::new();
        for (sheet, Sheet { part, name, id, .. }) in sheets.iter().enumerate() {
            found.sheets.push(name.clone());
            found.ids.push(id.clone());
            let relationships = package.relationships(part)?;
            for table in relationships.of_type(package.namespace(), "/table") {
                if known.insert(table.target.clone()) {
                    found
                        .tables
                        .extend(read_table(package, sheet, &table.target)?);
                }
            }
            for pivot in relationships.of_type(package.namespace(), "/pivotTable") {
                let part = &pivot.target;
                if !known.insert(part.clone()) {
                    continue;
                }
                let related = package.relationships(part)?;
                let mut related = related.of_type(package.namespace(), "/pivotCacheDefinition");
                let cache = match related.next().map(|cache| &cache.target) {
                    Some(target) => match caches.get(target) {
                        Some(cache) => Some(*cache),
                        None => {
                            caches.insert(target.clone(), found.caches.len());
                            found.caches.push(read_cache(package, target)?);
                            Some(found.caches.len() - 1)
                        }
                    },
                    None => None,
                };
                found
                    .pivots
                    .extend(read_pivot(package, sheet, part, cache)?);
            }
        }
        Ok(found)
    }

    /// The cells of a worksheet whose texts can be names.
    pub fn areas(&self, sheet: usize) -> Vec<Area> {
        let tables = self.tables.iter().filter(|table| table.sheet == sheet);
        let rows = tables.flat_map(|table| {
            let row = |has_row: bool, row| {
                has_row.then_some(Area {
                    first: CellReference {
                        row,
                        ..table.area.first
                    },
                    last: CellReference {
                        row,
                        ..table.area.last
                    },
                })
            };
            let header = row(table.has_header, table.area.first.row);
            [header, row(table.has_totals, table.area.last.row)]
        });
        let name = key(&self.sheets[sheet]);
        let caches = self.caches.iter().filter_map(|cache| match &cache.source {
            Source::Cells(sheet, area) if *sheet == name => Some(first_row(area)),
            _ => None,
        });
        let pivots = self.pivots.iter().filter(|pivot| pivot.sheet == sheet);
        let pivots = pivots.map(|pivot| pivot.area);
        rows.flatten().chain(caches).chain(pivots).collect()
    }

    /// The new names that follow from the texts of cells whose translation differs.
    pub fn rename(&self, texts: &CellTexts) -> NewNames {
        let mut new = NewNames::default();
        for table in &self.tables {
            let in_row = |has_row: bool, row: u32| {
                let cells = table.area.first.column..;
                let cells = cells.map(move |column| (table.sheet, row, column));
                let cells = cells.zip(&table.columns);
                let texts = cells.map(move |(cell, _)| texts.get(&cell).filter(|_| has_row));
                texts.map(|texts| texts.map(|(_, new)| new.clone()))
            };
            let totals = in_row(table.has_totals, table.area.last.row);
            new.totals.push(totals.collect());
            let mut columns: Vec<_> = in_row(table.has_header, table.area.first.row).collect();
            for column in &mut columns {
                column.take_if(|name| !can_be_name(name));
            }
            let wanted = columns.clone();
            number(&mut columns, table.columns.iter().map(|(_, name)| name));
            let mut renames = Renames::new();
            let cells = (table.area.first.column..).zip(&table.columns);
            for ((column, (_, old)), (name, wanted)) in cells.zip(columns.iter().zip(wanted)) {
                let cell = (table.sheet, table.area.first.row, column);
                match name {
                    Some(name) => {
                        renames.insert(key(old), name.clone());
                        let added =
                            wanted.and_then(|wanted| Some(name.strip_prefix(&wanted)?.to_owned()));
                        if let Some(added) = added.filter(|added| !added.is_empty()) {
                            new.headers.insert(cell, Header::Numbered(added));
                        }
                    }
                    None if table.has_header && texts.contains_key(&cell) => {
                        new.headers.insert(cell, Header::Kept);
                    }
                    None => {}
                }
            }
            if !renames.is_empty() {
                new.names.tables.insert(key(&table.name), renames);
            }
            new.columns.push(columns);
        }
        let mut comparisons = 0;
        // Of two worksheets with the same name, the first one counts.
        let names = self.sheets.iter().enumerate().rev();
        let sheets: HashMap<String, usize> =
            names.map(|(number, name)| (key(name), number)).collect();
        // The keys of the names of all fields, old and new.
        let mut taken = Vec::with_capacity(self.caches.len());
        for cache in &self.caches {
            let fields = cache.rename_fields(&new.names, &sheets, texts, &mut comparisons);
            let old = cache.fields.iter().map(|field| key(field));
            let all = old.chain(fields.values().map(|name| key(name)));
            taken.push(all.collect::<HashSet<String>>());
            new.fields.push(Rc::new(fields));
        }
        let mut comparisons = 0;
        for pivot in &self.pivots {
            let taken = pivot.cache.map(|cache| &taken[cache]);
            let data = pivot.rename_data(taken, texts, &mut comparisons);
            let fields = pivot.cache.map(|cache| Rc::clone(&new.fields[cache]));
            let fields = fields.unwrap_or_default();
            if !data.is_empty() || !fields.is_empty() {
                let sheet = key(&self.sheets[pivot.sheet]);
                new.names.pivots.entry(sheet).or_default().push(PivotNames {
                    area: pivot.area,
                    data: data.clone(),
                    fields,
                });
            }
            new.data.push(data);
        }
        new
    }

    /// The parts that change, with the new names in them.
    pub fn write(&self, package: &Package<'_>, new: &NewNames) -> Result<Vec<(String, Vec<u8>)>> {
        let mut changed = Vec::new();
        for (table, (columns, totals)) in
            self.tables.iter().zip(new.columns.iter().zip(&new.totals))
        {
            let mut column = None;
            let edits = change(package, &table.part, |tokens, start, edits| {
                match tokens.local(start) {
                    "tableColumn" => {
                        let number = column.map_or(0, |column| column + 1);
                        column = Some(number);
                        let of = |list: &[Option<String>]| list.get(number).cloned().flatten();
                        set(tokens, start, "name", of(columns).as_deref(), edits)?;
                        set(
                            tokens,
                            start,
                            "totalsRowLabel",
                            of(totals).as_deref(),
                            edits,
                        )?;
                    }
                    "calculatedColumnFormula" | "totalsRowFormula" => {
                        let sheet = &self.sheets[table.sheet];
                        rename_formula(tokens, start, &new.names, sheet, Some(&table.name), edits)?;
                    }
                    _ => {}
                }
                Ok(())
            })?;
            changed.extend(edits);
        }
        let caches = self.caches.iter().map(|cache| &cache.part).zip(&new.fields);
        let caches = caches.map(|(part, names)| (part, "cacheField", &**names));
        let pivots = self.pivots.iter().map(|pivot| &pivot.part).zip(&new.data);
        let pivots = pivots.map(|(part, names)| (part, "dataField", names));
        for (part, element, names) in caches.chain(pivots) {
            if names.is_empty() {
                continue;
            }
            changed.extend(change(package, part, |tokens, start, edits| {
                match tokens.local(start) == element {
                    true => replace_name(tokens, start, "name", names, edits),
                    false => Ok(()),
                }
            })?);
        }
        let slicers = SlicerNames::new(self, new);
        for part in package.parts() {
            let is_slicer = matches!(
                package.content_type(part),
                "application/vnd.ms-excel.slicerCache+xml"
                    | "application/vnd.ms-excel.timelineCache+xml"
            );
            if is_slicer && part.ends_with(".xml") {
                changed.extend(write_slicer(package, part, &slicers)?);
            }
        }
        Ok(changed)
    }
}

/// The new names of the columns and fields that slicers can be for.
struct SlicerNames<'n> {
    /// By the identifiers of the tables.
    tables: HashMap<&'n str, Option<&'n Renames>>,
    /// By the names of the pivot tables and the identifiers of their worksheets. If a slicer
    /// does not say the worksheet, the first one with the name counts.
    pivots: HashMap<(&'n str, Option<&'n str>), Option<&'n Renames>>,
}

impl<'n> SlicerNames<'n> {
    fn new(tables: &'n Tables, new: &'n NewNames) -> Self {
        let mut names = Self {
            tables: HashMap::new(),
            pivots: HashMap::new(),
        };
        for table in &tables.tables {
            let columns = new.names.tables.get(&key(&table.name));
            names.tables.entry(&table.id).or_insert(columns);
        }
        for pivot in &tables.pivots {
            let fields = pivot.cache.map(|cache| &*new.fields[cache]);
            for sheet in [None, Some(&*tables.ids[pivot.sheet])] {
                let pivot = (&*pivot.name, sheet);
                names.pivots.entry(pivot).or_insert(fields);
            }
        }
        names
    }
}

/// Changes the name of the column or field that the buttons of a slicer are for.
fn write_slicer(
    package: &Package<'_>,
    part: &str,
    new: &SlicerNames<'_>,
) -> Result<Option<(String, Vec<u8>)>> {
    let xml = package.read(part)?.text;
    let mut names: Option<&Renames> = None;
    elements(&xml, |tag| {
        let found = match tag.local_name().as_ref() {
            b"tableSlicerCache" => {
                let id = attribute(tag, "tableId")?;
                id.and_then(|id| new.tables.get(&*id).copied())
            }
            b"pivotTable" => {
                let name = attribute(tag, "name")?.map(|name| key(&name));
                let sheet = attribute(tag, "tabId")?;
                name.and_then(|name| new.pivots.get(&(&*name, sheet.as_deref())).copied())
            }
            _ => None,
        };
        names = names.or(found.flatten());
        Ok(())
    })
    .map_err(|error| malformed(part, &xml, error))?;
    let Some(names) = names else {
        return Ok(None);
    };
    change(package, part, |tokens, start, edits| {
        replace_name(tokens, start, "sourceName", names, edits)
    })
}

fn first_row(area: &Area) -> Area {
    Area {
        first: area.first,
        last: CellReference {
            row: area.first.row,
            ..area.last
        },
    }
}

/// Makes the new names different from each other, and from the old ones that stay, by adding a
/// number, as Excel does.
fn number<'n>(new: &mut [Option<String>], old: impl Iterator<Item = &'n String>) {
    let kept = old.zip(new.iter()).filter(|(_, new)| new.is_none());
    let mut taken: HashSet<String> = kept.map(|(old, _)| key(old)).collect();
    // Where to go on counting.
    let mut counts: HashMap<String, u32> = HashMap::new();
    for name in new.iter_mut().flatten() {
        let wanted = key(name);
        if taken.insert(wanted.clone()) {
            continue;
        }
        let count = counts.entry(wanted.clone()).or_insert(1);
        loop {
            *count += 1;
            if taken.insert(format!("{wanted}{count}")) {
                break;
            }
        }
        *name += &count.to_string();
    }
}

impl Cache {
    /// The new names of the fields that come from headers. `sheets` are the numbers of the
    /// worksheets by the keys of their names.
    fn rename_fields(
        &self,
        names: &Names,
        sheets: &HashMap<String, usize>,
        texts: &CellTexts,
        comparisons: &mut usize,
    ) -> Renames {
        if self.has_formula {
            return Renames::new();
        }
        let of_cells;
        let renames = match &self.source {
            Source::Table(table) => names.tables.get(table),
            Source::Cells(sheet, area) => {
                of_cells = sheets.get(sheet).map(|&sheet| {
                    let Area { first, last } = first_row(area);
                    let cells = (sheet, first.row, first.column)..=(sheet, last.row, last.column);
                    let is_valid = first.column <= last.column;
                    let texts = is_valid.then(|| texts.range(cells)).into_iter().flatten();
                    let texts = texts.take_while(|_| {
                        *comparisons += 1;
                        *comparisons <= MAX_COMPARISONS
                    });
                    let texts = texts.filter(|(_, (_, new))| can_be_name(new));
                    texts
                        .map(|(_, (old, new))| (key(old), new.clone()))
                        .collect::<Renames>()
                });
                of_cells.as_ref()
            }
            Source::Other => None,
        };
        let Some(renames) = renames else {
            return Renames::new();
        };
        let fields = self.fields.iter();
        let mut new: Vec<_> = fields
            .map(|field| renames.get(&key(field)).cloned())
            .collect();
        number(&mut new, self.fields.iter());
        let new = self.fields.iter().zip(new);
        new.filter_map(|(old, new)| Some((key(old), new?)))
            .collect()
    }
}

impl Pivot {
    /// The new names of the fields with values. They are in cells of the pivot table, and
    /// cannot be those of other fields, whose keys are `taken`.
    fn rename_data(
        &self,
        taken: Option<&HashSet<String>>,
        texts: &CellTexts,
        comparisons: &mut usize,
    ) -> Renames {
        let mut renames = Renames::new();
        let Area { first, last } = self.area;
        if self.data.is_empty() || first.row > last.row {
            return renames;
        }
        let old: HashSet<String> = self.data.iter().map(|name| key(name)).collect();
        let mut new_names = HashSet::new();
        let cells = (self.sheet, first.row, 0)..=(self.sheet, last.row, u32::MAX);
        for (&(_, _, column), (text, new)) in texts.range(cells) {
            *comparisons += 1;
            if *comparisons > MAX_COMPARISONS {
                break;
            }
            if !(first.column..=last.column).contains(&column) {
                continue;
            }
            let text = key(text);
            if !old.contains(&text) || !can_be_name(new) || renames.contains_key(&text) {
                continue;
            }
            let name = key(new);
            let is_free = !old.contains(&name) && !taken.is_some_and(|taken| taken.contains(&name));
            if is_free && new_names.insert(name) {
                renames.insert(text, new.clone());
            }
        }
        renames
    }
}

/// Reads a part with `read`, which is called for every element.
fn read_elements(
    package: &Package<'_>,
    part: &str,
    read: impl FnMut(&BytesStart<'_>) -> std::result::Result<(), String>,
) -> Result<()> {
    if package.archive().find(part).is_none() {
        return Ok(());
    }
    let xml = package.read(part)?.text;
    elements(&xml, read).map_err(|error| malformed(part, &xml, error))
}

fn read_table(package: &Package<'_>, sheet: usize, part: &str) -> Result<Option<Table>> {
    let mut table: Option<Table> = None;
    read_elements(package, part, |tag| {
        match (tag.local_name().as_ref(), &mut table) {
            (b"table", None) => {
                let area = attribute(tag, "ref")?;
                let Some(area) = area.and_then(|area| Area::parse(&area)) else {
                    return Ok(());
                };
                let has = |name, default: &str| {
                    let count = attribute(tag, name)?;
                    Ok::<_, String>(count.as_deref().unwrap_or(default) != "0")
                };
                table = Some(Table {
                    part: part.to_owned(),
                    sheet,
                    id: attribute(tag, "id")?.unwrap_or_default(),
                    name: match attribute(tag, "displayName")? {
                        Some(name) => name,
                        None => attribute(tag, "name")?.unwrap_or_default(),
                    },
                    area,
                    has_header: has("headerRowCount", "1")?,
                    has_totals: has("totalsRowCount", "0")?,
                    columns: Vec::new(),
                });
            }
            (b"tableColumn", Some(table)) => {
                let id = attribute(tag, "id")?.unwrap_or_default();
                table.columns.push((id, required(tag, "name")?));
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(table)
}

fn read_cache(package: &Package<'_>, part: &str) -> Result<Cache> {
    let mut cache = Cache {
        part: part.to_owned(),
        source: Source::Other,
        fields: Vec::new(),
        has_formula: false,
    };
    let mut is_worksheet = false;
    read_elements(package, part, |tag| {
        match tag.local_name().as_ref() {
            b"cacheSource" => {
                is_worksheet = attribute(tag, "type")?.as_deref() == Some("worksheet");
            }
            // With a relationship, it is in another workbook.
            b"worksheetSource" if is_worksheet => {
                let attributes = &mut tag.attributes();
                let mut attributes = attributes.with_checks(false).flatten();
                if attributes.any(|attribute| attribute.key.local_name().as_ref() == b"id") {
                    return Ok(());
                }
                let area = attribute(tag, "ref")?;
                let area = area.and_then(|area| Area::parse(&area));
                cache.source = match (attribute(tag, "name")?, attribute(tag, "sheet")?, area) {
                    (Some(name), ..) => Source::Table(key(&name)),
                    (None, Some(sheet), Some(area)) => Source::Cells(key(&sheet), area),
                    _ => Source::Other,
                };
            }
            b"cacheField" => {
                cache.has_formula |= attribute(tag, "formula")?.is_some();
                cache.fields.push(required(tag, "name")?);
            }
            b"calculatedItem" => cache.has_formula = true,
            _ => {}
        }
        Ok(())
    })?;
    Ok(cache)
}

fn read_pivot(
    package: &Package<'_>,
    sheet: usize,
    part: &str,
    cache: Option<usize>,
) -> Result<Option<Pivot>> {
    let mut name = String::new();
    let mut area = None;
    let mut data = Vec::new();
    read_elements(package, part, |tag| {
        match tag.local_name().as_ref() {
            b"pivotTableDefinition" if name.is_empty() => {
                name = key(&attribute(tag, "name")?.unwrap_or_default());
            }
            b"location" => {
                let cells = attribute(tag, "ref")?;
                area = cells.and_then(|cells| Area::parse(&cells));
            }
            b"dataField" => data.extend(attribute(tag, "name")?),
            _ => {}
        }
        Ok(())
    })?;
    Ok(area.map(|area| Pivot {
        part: part.to_owned(),
        sheet,
        name,
        area,
        cache,
        data,
    }))
}

/// Calls `write` for every element of a part, and returns the part if it changed.
pub(crate) fn change(
    package: &Package<'_>,
    part: &str,
    mut write: impl FnMut(&Tokens<'_>, usize, &mut Edits) -> std::result::Result<(), XmlError>,
) -> Result<Option<(String, Vec<u8>)>> {
    if package.archive().find(part).is_none() {
        return Ok(None);
    }
    let content = package.read(part)?;
    let text = &content.text;
    let fail = |error| malformed(part, text, error);
    let mut edits = Edits::new(text);
    let tokens = Tokens::new(text, &mut Symbols::default()).map_err(fail)?;
    for token in (0..tokens.len()).filter(|&token| tokens.kind(token) == Kind::Start) {
        write(&tokens, token, &mut edits).map_err(fail)?;
    }
    drop(tokens);
    edited(part, content, edits)
}

/// Changes the value of an attribute, if it is there and there is a new one.
fn set(
    tokens: &Tokens<'_>,
    start: usize,
    name: &str,
    value: Option<&str>,
    edits: &mut Edits,
) -> std::result::Result<(), XmlError> {
    let Some(value) = value else {
        return Ok(());
    };
    for attribute in tokens.attributes(start) {
        let attribute = attribute?;
        if attribute.namespace == Namespace::NONE && attribute.local == name {
            edits.replace(tokens.text(), attribute.span, false, |output| {
                output.push_str(&encode(value));
            });
            break;
        }
    }
    Ok(())
}

/// Changes the value of an attribute that is one of the old names.
fn replace_name(
    tokens: &Tokens<'_>,
    start: usize,
    name: &str,
    names: &Renames,
    edits: &mut Edits,
) -> std::result::Result<(), XmlError> {
    let old = tokens.attribute(start, Namespace::NONE, name)?;
    let new = old.and_then(|old| names.get(&key(&old)));
    set(tokens, start, name, new.map(String::as_str), edits)
}

/// A name as Excel writes it in an attribute.
fn encode(name: &str) -> String {
    let name = name.replace('\n', "_x000a_").replace('\r', "_x000d_");
    escape_attribute(&name.replace('\t', "_x0009_"))
}

/// Changes the names in the formula in the element that starts at `start`.
pub(crate) fn rename_formula(
    tokens: &Tokens<'_>,
    start: usize,
    names: &Names,
    sheet: &str,
    table: Option<&str>,
    edits: &mut Edits,
) -> std::result::Result<(), XmlError> {
    let end = tokens.partner(start);
    if start + 1 == end || edits.room_to_repeat() == 0 {
        return Ok(());
    }
    let formula = characters_in(tokens, start)?;
    let old = formula.len();
    if let Some(formula) = names.rename(&formula, sheet, table)
        && edits.repeat(formula.len().saturating_sub(old))
    {
        let content = tokens.bytes(&(start + 1..end));
        edits.replace(tokens.text(), content, false, |output| {
            output.push_str(&escape_text(&formula));
        });
    }
    Ok(())
}
