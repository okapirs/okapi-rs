//! Cells of a worksheet, and ranges of them.

use std::borrow::Cow;
use std::fmt;

/// The number of columns in a worksheet.
pub(crate) const COLUMNS: u32 = 16_384;
/// The number of rows.
pub(crate) const ROWS: u32 = 1_048_576;

/// A name in a form that is the same in upper and lower case, as formulas do not distinguish
/// them. Like Java, this goes by single characters.
pub(crate) fn fold_case(name: &str) -> String {
    let fold = |character: char| {
        let mut upper = character.to_uppercase();
        let upper = match (upper.next(), upper.next()) {
            (Some(upper), None) => upper,
            _ => character,
        };
        upper.to_lowercase().next().unwrap_or(upper)
    };
    name.chars().map(fold).collect()
}

/// The place of a cell. Both numbers begin with 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct CellReference {
    pub row: u32,
    pub column: u32,
}

impl CellReference {
    /// Reads a reference such as `AB12`.
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.find(|c: char| !c.is_ascii_alphabetic())?;
        let (letters, row) = text.split_at(digits);
        if !row.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let column = column_number(letters)?;
        let row = row.parse().ok()?;
        (row > 0).then_some(Self { row, column })
    }

    /// Reads a reference in a formula, which has only capital letters.
    fn parse_absolute(text: &str) -> Option<Self> {
        let text = text.strip_prefix('$').unwrap_or(text);
        if text.contains(|c: char| c.is_ascii_lowercase()) {
            return None;
        }
        let digits = text.find(|c: char| !c.is_ascii_alphabetic())?;
        match text[digits..].strip_prefix('$') {
            Some(_) if digits == 0 => None,
            Some(row) => Self::parse(&format!("{}{row}", &text[..digits])),
            None => Self::parse(text),
        }
    }
}

impl fmt::Display for CellReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", ColumnName(self.column), self.row)
    }
}

/// The number of a column with a name such as `AB`.
pub(crate) fn column_number(name: &str) -> Option<u32> {
    let is_name = (1..=3).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphabetic());
    let digit = |letter: u8| u32::from(letter.to_ascii_uppercase() - b'A') + 1;
    let number = is_name.then(|| name.bytes().fold(0, |sum, b| sum * 26 + digit(b)));
    number.filter(|number| *number <= COLUMNS)
}

/// The number of a column, shown as its name.
pub(crate) struct ColumnName(pub u32);

impl fmt::Display for ColumnName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut letters = [0; 3];
        let mut start = letters.len();
        let mut column = self.0;
        while column > 0 && start > 0 {
            start -= 1;
            letters[start] = b'A' + ((column - 1) % 26) as u8;
            column = (column - 1) / 26;
        }
        f.write_str(str::from_utf8(&letters[start..]).unwrap_or_default())
    }
}

/// A rectangle of cells, given by its first and its last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Area {
    pub first: CellReference,
    pub last: CellReference,
}

impl Area {
    pub fn of(cell: CellReference) -> Self {
        Self {
            first: cell,
            last: cell,
        }
    }

    /// Reads a range such as `A1:B2`, or a single cell.
    pub fn parse(text: &str) -> Option<Self> {
        Self::parse_with(text, CellReference::parse)
    }

    fn parse_with(text: &str, parse: fn(&str) -> Option<CellReference>) -> Option<Self> {
        Some(match text.split_once(':') {
            Some((first, last)) => Self {
                first: parse(first)?,
                last: parse(last)?,
            },
            None => Self::of(parse(text)?),
        })
    }

    pub fn contains(&self, cell: CellReference) -> bool {
        (self.first.row..=self.last.row).contains(&cell.row)
            && (self.first.column..=self.last.column).contains(&cell.column)
    }
}

/// Reads a reference in a formula, such as `$A$1` or `'My sheet'!$A$1:$B$2`: the name of the
/// worksheet, empty if there is none, and the cells.
pub(crate) fn reference(formula: &str) -> Option<(Cow<'_, str>, Area)> {
    let (sheet, area) = match formula.strip_prefix('\'') {
        Some(quoted) => {
            // Two quotes stand for one in the name.
            let mut end = quoted.find('\'')?;
            while quoted[end + 1..].starts_with('\'') {
                end += 2 + quoted[end + 2..].find('\'')?;
            }
            let area = quoted[end + 1..].strip_prefix('!')?;
            (Cow::Owned(quoted[..end].replace("''", "'")), area)
        }
        None => {
            let (sheet, area) = formula.split_once('!').unwrap_or(("", formula));
            let is_special = |c: char| c.is_whitespace() || "'![]()\"&,:;+-*/^<>=".contains(c);
            if sheet.contains(is_special) {
                return None;
            }
            (Cow::Borrowed(sheet), area)
        }
    };
    Some((
        sheet,
        Area::parse_with(area, CellReference::parse_absolute)?,
    ))
}

/// Cells of another worksheet that an array formula shows.
#[derive(Debug, Clone)]
pub(crate) struct ShownArea {
    /// The name of that worksheet, as [`fold_case`] returns it.
    pub sheet: String,
    pub area: Area,
    /// The place of the first cell with the formula.
    shown_at: CellReference,
}

impl ShownArea {
    /// What the formula in the cells `at` shows if it is nothing but a reference, such as
    /// `'My sheet'!$A$1:$B$2`.
    pub fn of_formula(at: Area, formula: &str) -> Option<Self> {
        let (sheet, mut area) = reference(formula)?;
        if sheet.is_empty() {
            return None;
        }
        // The formula can have less cells than it refers to.
        let last = |first: u32, last: u32, start: u32, end: u32| {
            last.min(first.saturating_add(end.saturating_sub(start)))
        };
        let (from, to) = (area.first, &mut area.last);
        to.row = last(from.row, to.row, at.first.row, at.last.row);
        to.column = last(from.column, to.column, at.first.column, at.last.column);
        Some(Self {
            sheet: fold_case(&sheet),
            area,
            shown_at: at.first,
        })
    }

    /// Where the formula shows a cell of the area.
    pub fn shown_at(&self, cell: CellReference) -> CellReference {
        CellReference {
            row: self.shown_at.row + (cell.row - self.area.first.row),
            column: self.shown_at.column + (cell.column - self.area.first.column),
        }
    }
}

/// Numbers of rows or columns.
#[derive(Debug, Clone, Default)]
pub(crate) struct Spans {
    /// Sorted, with others between them.
    list: Vec<(u32, u32)>,
}

impl FromIterator<(u32, u32)> for Spans {
    fn from_iter<I: IntoIterator<Item = (u32, u32)>>(spans: I) -> Self {
        let mut spans: Vec<_> = spans.into_iter().filter(|(a, b)| a <= b).collect();
        spans.sort_unstable();
        let mut list: Vec<(u32, u32)> = Vec::new();
        for (first, last) in spans {
            match list.last_mut() {
                Some(before) if first <= before.1.saturating_add(1) => {
                    before.1 = before.1.max(last);
                }
                _ => list.push((first, last)),
            }
        }
        Self { list }
    }
}

impl Spans {
    /// Whether all numbers from `first` to `last` are here.
    pub fn cover(&self, first: u32, last: u32) -> bool {
        let next = self.list.partition_point(|span| span.0 <= first);
        next > 0 && self.list[next - 1].1 >= last
    }

    pub fn contains(&self, number: u32) -> bool {
        self.cover(number, number)
    }

    /// Whether any of the numbers from `first` to `last` is here.
    pub fn overlap(&self, first: u32, last: u32) -> bool {
        self.within(first, last).next().is_some()
    }

    /// The numbers from `first` to `last` that are here.
    pub fn within(&self, first: u32, last: u32) -> impl Iterator<Item = u32> {
        let next = self.list.partition_point(|span| span.1 < first);
        let spans = self.list[next..]
            .iter()
            .take_while(move |span| span.0 <= last);
        spans.flat_map(move |span| span.0.max(first)..=span.1.min(last))
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The numbers in either of them.
    pub fn with(&self, other: &Self) -> Self {
        self.list.iter().chain(&other.list).copied().collect()
    }
}

/// More comparisons of cells with areas than this are an error. No document that is in use
/// comes near.
const MAX_COMPARISONS: usize = 500_000_000;

/// Says for each of `cells` whether it is in one of `areas` that `matches`. Fails if that
/// takes too long.
pub(crate) fn in_areas<A>(
    cells: &[CellReference],
    areas: &[A],
    area_of: impl Fn(&A) -> Area,
    matches: impl Fn(&A, CellReference) -> bool,
) -> Result<Vec<bool>, String> {
    let mut found = vec![false; cells.len()];
    if areas.is_empty() {
        return Ok(found);
    }
    let mut areas: Vec<(Area, &A)> = areas.iter().map(|area| (area_of(area), area)).collect();
    areas.sort_by_key(|(area, _)| area.first.row);
    let mut areas = areas.into_iter().peekable();
    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by_key(|&cell| cells[cell].row);
    // The areas that the current row is in.
    let mut open: Vec<(Area, &A)> = Vec::new();
    let mut row = 0;
    let mut comparisons = 0;
    for index in order {
        let cell = cells[index];
        if cell.row != row {
            row = cell.row;
            comparisons += open.len();
            open.retain(|(area, _)| area.last.row >= row);
            while let Some(area) = areas.next_if(|(area, _)| area.first.row <= row) {
                if area.0.last.row >= row {
                    open.push(area);
                }
            }
        }
        let is_match = |(area, item): &(Area, &A)| area.contains(cell) && matches(item, cell);
        let place = open.iter().position(is_match);
        found[index] = place.is_some();
        comparisons += place.unwrap_or(open.len());
        if comparisons > MAX_COMPARISONS {
            return Err("there are too many ranges of cells".to_owned());
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(text: &str) -> CellReference {
        CellReference::parse(text).unwrap()
    }

    #[test]
    fn references_are_read_and_written() {
        for (text, row, column) in [
            ("A1", 1, 1),
            ("Z20", 20, 26),
            ("AA3", 3, 27),
            ("XFD1048576", 1_048_576, 16_384),
        ] {
            assert_eq!(cell(text), CellReference { row, column });
            assert_eq!(cell(text).to_string(), text);
        }
        for text in ["", "A", "1", "A0", "XFE1", "AAAA1", "A1B", "A+1", "$A$1"] {
            assert_eq!(CellReference::parse(text), None, "{text}");
        }
    }

    #[test]
    fn array_formulas_show_cells() {
        let shown = |at: &str, formula: &str| {
            let shown = ShownArea::of_formula(Area::parse(at).unwrap(), formula)?;
            let Area { first, last } = shown.area;
            Some(format!("{} {first} {last}", shown.sheet))
        };
        assert_eq!(
            shown("B2:C9", "Data!$A$1:B3").as_deref(),
            Some("data A1 B3")
        );
        assert_eq!(
            shown("A1:A2", "'It''s here!'!A1:C5").as_deref(),
            Some("it's here! A1 A2")
        );
        assert_eq!(shown("A1", "Data!C7").as_deref(), Some("data C7 C7"));
        for formula in [
            "A1:B2",
            "SUM(Data!A1:B2)",
            "Data!A1+1",
            "Data!A:B",
            "[1]Data!A1",
            "'a'b'!A1",
            "'a''!A1",
            "'a",
            "Data!a1",
            "!A1",
        ] {
            assert_eq!(shown("A1:B2", formula), None, "{formula}");
        }
        let shown = ShownArea::of_formula(Area::parse("C5:D9").unwrap(), "x!A2:B4").unwrap();
        assert_eq!(shown.shown_at(cell("B3")), cell("D6"));
    }

    #[test]
    fn names_have_no_case() {
        for (a, b) in [("ÉTÉ 1", "été 1"), ("İstanbul", "istanbul"), ("Σας", "ΣΑΣ")] {
            assert_eq!(fold_case(a), fold_case(b));
        }
        assert_ne!(fold_case("Straße"), fold_case("STRASSE"));
    }

    #[test]
    fn long_names_are_read_once() {
        let name = "a''!".repeat(100_000);
        let area = Area::parse("A1").unwrap();
        assert!(ShownArea::of_formula(area, &format!("'{name}")).is_none());
        let shown = ShownArea::of_formula(area, &format!("'{name}'!A1")).unwrap();
        assert_eq!(shown.sheet.len(), 300_000);
    }

    #[test]
    fn spans_are_joined() {
        let spans: Spans = [(5, 6), (1, 2), (3, 3), (9, 8), (12, 20), (13, 14)]
            .into_iter()
            .collect();
        assert!(spans.cover(1, 3) && spans.cover(14, 20) && spans.contains(6));
        assert!(!spans.cover(1, 5) && !spans.contains(9) && !spans.contains(21));
        assert!(!Spans::default().contains(1));
        assert_eq!(
            spans.within(2, 13).collect::<Vec<_>>(),
            [2, 3, 5, 6, 12, 13]
        );
        assert!(spans.overlap(4, 5) && spans.overlap(20, 90));
        assert!(!spans.overlap(4, 4) && !spans.overlap(7, 11) && !spans.overlap(21, 90));
        let all = spans.with(&[(4, 4), (30, 30)].into_iter().collect());
        assert!(all.cover(1, 6) && all.contains(30) && !all.contains(7));
    }

    #[test]
    fn cells_are_found_in_areas() {
        let cells = ["B9", "A1", "C3", "B3", "A20", "D3"].map(cell);
        let areas = ["A1:B3", "B3:C4", "A9:B9", "A2:A30"].map(|area| Area::parse(area).unwrap());
        let found = in_areas(&cells, &areas, |area| *area, |_, _| true).unwrap();
        assert_eq!(found, [true, true, true, true, true, false]);
        let found = in_areas(&cells, &areas, |area| *area, |_, cell| cell.row == 3).unwrap();
        assert_eq!(found, [false, false, true, true, false, false]);
    }
}
