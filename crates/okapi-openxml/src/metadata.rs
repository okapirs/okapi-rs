//! What some cells of a worksheet say about others in the same row, if options name them.

use std::collections::HashMap;
use std::sync::Arc;

use okapi_core::{ContextGroup, GroupMeta, UnitMeta};

use crate::excel_config::SheetRules;
use crate::part::is_whitespace;
use crate::ranges::{Area, CellReference, ColumnName, column_number};

/// How long a translation can be, or another limit for its size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Limit {
    size: Size,
    value: String,
    unit: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Size {
    MaxWidth,
    MinWidth,
    MaxHeight,
    MinHeight,
}

const SIZES: [(&str, &str, Size); 4] = [
    ("maxwidth", "mxw", Size::MaxWidth),
    ("minwidth", "mnw", Size::MinWidth),
    ("maxheight", "mxh", Size::MaxHeight),
    ("minheight", "mnh", Size::MinHeight),
];

/// The units of sizes, and their short names.
const UNITS: [(&str, &str); 14] = [
    ("char", "ch"),
    ("byte", "b"),
    ("col", "col"),
    ("cm", "cm"),
    ("dlgunit", "du"),
    ("em", "em"),
    ("ex", "ex"),
    ("glyph", "g"),
    ("in", "in"),
    ("mm", "mm"),
    ("percent", "pct"),
    ("pixel", "px"),
    ("point", "pt"),
    ("row", "r"),
];

impl Limit {
    /// A number of characters.
    fn characters(value: &str) -> Self {
        Self {
            size: Size::MaxWidth,
            value: value.to_owned(),
            unit: UNITS[0].0,
        }
    }

    /// Reads a limit such as `C:7:mxw:px`: the column that it is for, the number, and if they
    /// are there, the size that it is about and the unit.
    fn parse(text: &str) -> Option<(u32, Self)> {
        let text = text.trim_end_matches(':');
        let parts: Vec<&str> = text.split(':').take(5).collect();
        let is = |name: &str, part: &str| name.eq_ignore_ascii_case(part);
        let size = parts.get(2).and_then(|part| {
            let found = SIZES
                .iter()
                .find(|(name, short, _)| is(name, part) || is(short, part));
            found.map(|(_, _, size)| *size)
        });
        let unit = parts.get(3).filter(|_| parts.len() == 4).and_then(|part| {
            let found = UNITS
                .iter()
                .find(|(name, short)| is(name, part) || is(short, part));
            found.map(|(name, _)| *name)
        });
        let limit = Self {
            size: size.unwrap_or(Size::MaxWidth),
            value: (*parts.get(1)?).to_owned(),
            unit: unit.unwrap_or(UNITS[0].0),
        };
        Some((column_number(parts[0])?, limit))
    }
}

/// The limits for the cells of each column, not more than one for each size.
#[derive(Debug, Default)]
struct Limits(HashMap<u32, Vec<Limit>>);

impl Limits {
    /// Adds a limit to those that `before` has, unless the column has some here already.
    fn add(&mut self, column: u32, limit: Limit, before: Option<&Self>) {
        let start = || before.and_then(|before| before.0.get(&column).cloned());
        let limits = self
            .0
            .entry(column)
            .or_insert_with(|| start().unwrap_or_default());
        let place = limits.iter().position(|known| known.size == limit.size);
        match place {
            // There is no limit then.
            Some(place) if limit.value == "0" => {
                limits.remove(place);
            }
            Some(place) => limits[place] = limit,
            None if limit.value == "0" => {}
            None => limits.push(limit),
        }
    }
}

/// About as much as a limit takes in comparison with a character.
const LIMIT: usize = 50;

/// What the cells of a worksheet say, one row after another.
pub(crate) struct Metadata<'r> {
    rules: &'r SheetRules,
    /// The texts in rows with headers, by the first and the last column of their cells.
    headers: Vec<((u32, u32), String)>,
    /// The headers of columns that were looked up, and how many there were then.
    names: HashMap<(u32, u32), (usize, Option<String>)>,
    /// The limits for all rows.
    limits: Limits,
    /// How much text there is in all of this.
    pub size: usize,
}

/// What the cells in a row say.
#[derive(Debug, Default)]
pub(crate) struct RowMetadata {
    limits: Limits,
    context: Vec<(String, String)>,
}

/// A cell can be about others because of its row, its column or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum About {
    /// It says what the metadata in its columns is.
    Header,
    /// A limit, by its place in the rules.
    Limit(usize),
    Row,
    Nothing,
}

impl SheetRules {
    /// Whether a cell counts even if there is no text in it. `area` is that of the cell and those
    /// merged with it.
    pub fn has_metadata_in(&self, area: Area) -> bool {
        let Area { first, last } = area;
        self.metadata_rows.overlap(first.row, last.row)
            || self.all_metadata_columns.overlap(first.column, last.column)
    }

    /// Whether a cell says something about the texts of others, or about what others say.
    pub fn is_about_others(&self, area: Area) -> bool {
        self.about(area) != About::Nothing
    }

    /// What a cell is about.
    pub fn about(&self, area: Area) -> About {
        let Area { first, last } = area;
        if !self.all_metadata_columns.overlap(first.column, last.column) {
            return About::Nothing;
        }
        if self.metadata_rows.overlap(first.row, last.row) {
            return About::Header;
        }
        let mut columns = self.limit_columns.iter();
        match columns.position(|(column, _)| *column == first.column) {
            Some(limit) => About::Limit(limit),
            None => About::Row,
        }
    }
}

impl<'r> Metadata<'r> {
    pub fn new(rules: &'r SheetRules) -> Self {
        let mut limits = Limits::default();
        for (column, value) in &rules.limits {
            limits.add(*column, Limit::characters(value), None);
        }
        Self {
            rules,
            headers: Vec::new(),
            names: HashMap::new(),
            limits,
            size: 0,
        }
    }

    /// Adds the text of a cell in the row that `row` is for. `is_string` says that it is not a
    /// number or such. The cells of a row have to come in order.
    pub fn add(&mut self, row: &mut RowMetadata, area: Area, text: &str, is_string: bool) {
        let is_blank = is_string && text.chars().all(is_whitespace);
        if is_blank {
            return;
        }
        let columns = (area.first.column, area.last.column);
        self.size += text.len();
        match self.rules.about(area) {
            About::Header => self.headers.push((columns, text.to_owned())),
            About::Limit(_) if text.contains(':') => {
                for (column, limit) in text.split(',').filter_map(Limit::parse) {
                    self.size += LIMIT;
                    row.limits.add(column, limit, Some(&self.limits));
                }
            }
            About::Limit(limit) => {
                for &column in &self.rules.limit_columns[limit].1 {
                    self.size += text.len();
                    let limit = Limit::characters(text);
                    row.limits.add(column, limit, Some(&self.limits));
                }
            }
            About::Row => {
                let name = self.name_of(columns);
                self.size += name.len();
                row.context.push((name, text.to_owned()));
            }
            About::Nothing => {}
        }
    }

    /// What the metadata in these columns is called: the headers above it, or the columns.
    fn name_of(&mut self, (first, last): (u32, u32)) -> String {
        let (known, name) = self.names.entry((first, last)).or_default();
        // Looking at a header takes about as long as a character.
        self.size += self.headers.len() - *known;
        for ((start, end), text) in &self.headers[*known..] {
            if *start <= last && *end >= first {
                match name {
                    Some(name) => name.extend([";", text]),
                    None => *name = Some(text.clone()),
                }
                self.size += text.len();
            }
        }
        *known = self.headers.len();
        if let Some(name) = name.as_ref().filter(|name| !name.is_empty()) {
            return name.clone();
        }
        let columns = self.rules.metadata_columns.within(first, last);
        let columns = columns.map(|column| ColumnName(column).to_string());
        columns.collect::<Vec<_>>().join(";")
    }

    /// The limits for the translation of a cell.
    pub fn of_unit(&mut self, row: &RowMetadata, cell: CellReference) -> Option<Arc<UnitMeta>> {
        let limits = row.limits.0.get(&cell.column);
        let limits = limits.or_else(|| self.limits.0.get(&cell.column))?;
        // All of them have the same unit in XLIFF.
        let unit = limits.last()?.unit;
        let mut meta = UnitMeta {
            size_unit: Some(unit.to_owned()),
            ..UnitMeta::default()
        };
        for limit in limits {
            let place = match limit.size {
                Size::MaxWidth => &mut meta.max_width,
                Size::MinWidth => &mut meta.min_width,
                Size::MaxHeight => &mut meta.max_height,
                Size::MinHeight => &mut meta.min_height,
            };
            self.size += limit.value.len();
            *place = Some(limit.value.clone());
        }
        Some(Arc::new(meta))
    }
}

impl RowMetadata {
    /// What it says about all units of the row, and leaves only the limits.
    pub fn take_context(&mut self, as_notes: bool) -> Option<Box<GroupMeta>> {
        let context = std::mem::take(&mut self.context);
        if context.is_empty() {
            return None;
        }
        Some(Box::new(match as_notes {
            true => GroupMeta {
                context: None,
                notes: context.into_iter().map(|(_, value)| value).collect(),
            },
            false => GroupMeta {
                context: Some(ContextGroup {
                    name: "row-metadata".to_owned(),
                    context,
                }),
                notes: Vec::new(),
            },
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel_config::{ExcelConfig, WorksheetConfig, WorksheetRules};

    fn list(text: &str) -> Vec<String> {
        text.split(',')
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
            .collect()
    }

    fn rules(targets: &str, limits: &str, columns: &str) -> SheetRules {
        let config = WorksheetConfig {
            name: ".*".to_owned(),
            target_columns: list(targets),
            max_characters: list(limits),
            metadata_rows: vec![1, 2],
            metadata_columns: list(columns),
            ..WorksheetConfig::default()
        };
        let config = ExcelConfig {
            worksheets: vec![config],
            ..ExcelConfig::default()
        };
        WorksheetRules::new(&config).unwrap().of("x")
    }

    /// The sizes for a cell in a column, if the cells of its row have these texts.
    fn sizes(rules: &SheetRules, texts: &[(&str, &str)], cell: &str) -> Option<String> {
        let mut metadata = Metadata::new(rules);
        let mut row = RowMetadata::default();
        for (place, text) in texts {
            metadata.add(&mut row, Area::parse(place).unwrap(), text, true);
        }
        let meta = metadata.of_unit(&row, CellReference::parse(cell).unwrap())?;
        let sizes = [
            &meta.min_width,
            &meta.max_width,
            &meta.min_height,
            &meta.max_height,
        ];
        let sizes = sizes.map(|size| size.as_deref().unwrap_or("-"));
        Some(format!(
            "{} {}",
            sizes.join(" "),
            meta.size_unit.as_deref().unwrap()
        ))
    }

    #[test]
    fn translations_have_limits() {
        let rules = rules("A,B,C,E", "10,D,D:20,F:x", "");
        let of = |texts: &[(&str, &str)], cell| sizes(&rules, texts, cell);
        assert_eq!(of(&[], "A5").as_deref(), Some("- 10 - - char"));
        assert_eq!(of(&[], "B5"), None);
        assert_eq!(of(&[], "C5").as_deref(), Some("- 20 - - char"));
        let own = [("D5", "7")];
        assert_eq!(of(&own, "B5").as_deref(), Some("- 7 - - char"));
        assert_eq!(of(&own, "C5").as_deref(), Some("- 7 - - char"));
        assert_eq!(of(&own, "A5").as_deref(), Some("- 10 - - char"));
        assert_eq!(of(&[("D5", "0")], "C5"), None);
        assert_eq!(of(&[("D5", " ")], "C5").as_deref(), Some("- 20 - - char"));
        assert_eq!(of(&[("F5", "8")], "E5").as_deref(), Some("- 8 - - char"));
        // The rows with headers have no limits for others.
        assert_eq!(of(&[("D2", "7")], "B2"), None);

        let texts = [(
            "D5",
            "A:1:MNW:px,A:2:maxheight:cm:x,A:3:?:b,b:4,A,:9,A:0:mxh,Z:5::::",
        )];
        assert_eq!(of(&texts, "A5").as_deref(), Some("1 3 - - pixel"));
        assert_eq!(of(&texts, "B5").as_deref(), Some("- 4 - - char"));
        assert_eq!(of(&texts, "Z5").as_deref(), Some("- 5 - - char"));
    }

    #[test]
    fn rows_have_context() {
        let rules = rules("", "", "B,C,E,F,G");
        let mut metadata = Metadata::new(&rules);
        let mut read = |cells: &[(&str, &str, bool)], as_notes| {
            let mut row = RowMetadata::default();
            for (place, text, is_string) in cells {
                metadata.add(&mut row, Area::parse(place).unwrap(), text, *is_string);
            }
            row.take_context(as_notes)
        };
        let headers = [
            ("A1", "no", true),
            ("B1:C1", "both", true),
            ("E1", " ", true),
            ("F1", "", false),
        ];
        assert_eq!(read(&headers, false), None);
        assert_eq!(read(&[("C2", "one", true)], false), None);
        assert_eq!(read(&[("G2", "", false)], false), None);
        let cells = [
            ("A3", "no", true),
            ("B3", "b", true),
            ("C3", "", false),
            ("C3:F3", "c", true),
            ("E3", "\n", true),
            ("E3", "\u{a0}", true),
            ("E3", "e", true),
            ("F3", "f", true),
        ];
        let meta = read(&cells, false).unwrap();
        let context = meta.context.unwrap();
        assert_eq!(context.name, "row-metadata");
        let expected = [
            ("both", "b"),
            ("both;one", ""),
            ("both;;one", "c"),
            ("E", "\u{a0}"),
            ("E", "e"),
            ("F", "f"),
        ];
        let expected = expected.map(|(name, value)| (name.to_owned(), value.to_owned()));
        assert_eq!(context.context, expected);
        let notes = read(&cells, true).unwrap().notes;
        assert_eq!(notes, ["b", "", "c", "\u{a0}", "e", "f"]);
    }
}
