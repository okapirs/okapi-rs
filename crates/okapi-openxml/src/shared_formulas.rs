//! References in formulas, and what a formula is in the other cells that share it.

use std::collections::HashSet;
use std::fmt::Write;
use std::ops::Range;

use crate::formulas::{after_bracket, after_quoted, is_in_name};
use crate::ranges::{COLUMNS, CellReference, ColumnName, ROWS, column_number, fold_case};

/// Excel does not have longer formulas.
const MAX_LENGTH: usize = 8192;

/// A formula with the references in it.
#[derive(Debug)]
pub(crate) struct ParsedFormula {
    text: String,
    /// The cell that it is written for.
    place: CellReference,
    references: Vec<FoundReference>,
}

/// A cell such as `$A1`, or several of them such as `A1:B2`, `A:$B` or `1:2`.
#[derive(Debug)]
struct FoundReference {
    first: Corner,
    last: Option<Corner>,
    /// Whether it is in another worksheet.
    is_elsewhere: bool,
}

/// The names of worksheets, as [`fold_case`] returns them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SheetNames<'a> {
    /// That of the worksheet with the formula.
    pub own: &'a str,
    pub all: &'a HashSet<String>,
}

/// What is before a colon, if that can be the first side of a reference.
struct Before {
    corner: Corner,
    /// Whether it has the name of a worksheet, and whether that is another one.
    has_sheet: bool,
    is_elsewhere: bool,
}

/// One side of a reference. It has a column, a row or both.
#[derive(Debug)]
struct Corner {
    span: Range<usize>,
    column: Option<Number>,
    row: Option<Number>,
}

#[derive(Debug, Clone, Copy)]
struct Number {
    value: u32,
    /// Whether it has a `$`, so that it is the same in all cells.
    is_fixed: bool,
}

impl Number {
    /// The number in a cell that is this far away. After the last one comes the first one.
    fn moved(self, from: u32, to: u32, count: u32) -> u32 {
        if self.is_fixed {
            return self.value;
        }
        let moved = i64::from(self.value) - 1 + i64::from(to) - i64::from(from);
        // The remainder is less than the count.
        moved.rem_euclid(i64::from(count)) as u32 + 1
    }
}

impl Corner {
    /// Reads `$A$1`, `$A` or `$1`.
    fn parse(formula: &str, span: Range<usize>) -> Option<Self> {
        let text = &formula[span.clone()];
        let number = |text: &str, read: fn(&str) -> Option<u32>| {
            let digits = text.strip_prefix('$');
            let value = read(digits.unwrap_or(text))?;
            let is_fixed = digits.is_some();
            Some(Number { value, is_fixed })
        };
        let row = |text: &str| -> Option<u32> {
            // `A01` is a name.
            let is_row = !text.starts_with('0') && text.bytes().all(|b| b.is_ascii_digit());
            let row = text.parse().ok().filter(|_| is_row);
            row.filter(|row| *row <= ROWS)
        };
        let letters = usize::from(text.starts_with('$'));
        let is_letter = |c: char| c.is_ascii_alphabetic();
        let end = text[letters..].find(|c| !is_letter(c));
        let end = end.map_or(text.len(), |end| letters + end);
        let (column, row) = if end == letters {
            (None, Some(number(text, row)?))
        } else {
            let (column, rest) = text.split_at(end);
            let rest = match rest {
                "" => None,
                rest => Some(number(rest, row)?),
            };
            (Some(number(column, column_number)?), rest)
        };
        Some(Self { span, column, row })
    }

    fn is_cell(&self) -> bool {
        self.column.is_some() && self.row.is_some()
    }

    /// Whether the two are the sides of one reference.
    fn goes_with(&self, last: &Self) -> bool {
        self.column.is_some() == last.column.is_some() && self.row.is_some() == last.row.is_some()
    }

    /// The column and the row in another cell than the one that the formula is written for.
    fn moved(&self, from: CellReference, to: CellReference) -> (Option<u32>, Option<u32>) {
        let column = self.column;
        let column = column.map(|column| column.moved(from.column, to.column, COLUMNS));
        let row = self.row.map(|row| row.moved(from.row, to.row, ROWS));
        (column, row)
    }
}

impl ParsedFormula {
    /// Reads the formula of a cell, or returns nothing if it is empty, too long or none at all.
    pub fn new(text: String, place: CellReference, sheets: SheetNames<'_>) -> Option<Self> {
        if text.trim().is_empty() || text.len() > MAX_LENGTH {
            return None;
        }
        let references = references(&text, sheets)?;
        Some(Self {
            text,
            place,
            references,
        })
    }

    /// What the formula is in another cell that shares it.
    pub fn at(&self, place: CellReference) -> String {
        let mut moved = String::with_capacity(self.text.len());
        let mut copied = 0;
        let corners = self.references.iter();
        let corners = corners.flat_map(|found| [Some(&found.first), found.last.as_ref()]);
        for corner in corners.flatten() {
            moved.push_str(&self.text[copied..corner.span.start]);
            let sign = |number: Option<Number>| match number {
                Some(Number { is_fixed: true, .. }) => "$",
                _ => "",
            };
            let (column, row) = corner.moved(self.place, place);
            // Writing to a string cannot fail.
            if let Some(column) = column {
                let _ = write!(moved, "{}{}", sign(corner.column), ColumnName(column));
            }
            if let Some(row) = row {
                let _ = write!(moved, "{}{row}", sign(corner.row));
            }
            copied = corner.span.end;
        }
        moved + &self.text[copied..]
    }

    /// Whether the formula, in the cell `place`, has another cell of the same worksheet in it.
    pub fn refers_to(&self, place: CellReference, cell: CellReference) -> bool {
        let is_between = |first: Option<u32>, last: Option<u32>, number: u32| match first.zip(last)
        {
            Some((first, last)) => (first.min(last)..=first.max(last)).contains(&number),
            // All of them.
            None => true,
        };
        self.references.iter().any(|found| {
            let first = found.first.moved(self.place, place);
            let last = found.last.as_ref();
            let last = last.map_or(first, |last| last.moved(self.place, place));
            !found.is_elsewhere
                && is_between(first.0, last.0, cell.column)
                && is_between(first.1, last.1, cell.row)
        })
    }
}

/// The name of a worksheet without its quotes, as [`fold_case`] returns it.
fn sheet_name(name: &str) -> String {
    let quoted = name.strip_prefix('\'');
    let quoted = quoted.and_then(|name| name.strip_suffix('\''));
    quoted.map_or_else(
        || fold_case(name),
        |name| fold_case(&name.replace("''", "'")),
    )
}

/// Goes on after the name of a worksheet that has `before` in front of it: with that if both are
/// the sides of a reference. `name` is where the name is.
fn after_sheet(
    before: Before,
    (formula, name): (&str, Range<usize>),
    sheets: SheetNames<'_>,
    found: &mut Vec<FoundReference>,
) -> Option<Before> {
    // Some programs write `Q1:Dec!A1` for two worksheets with these names, so `Q1` is no cell.
    let is_sheet = || {
        let first = &formula[before.corner.span.clone()];
        sheets.all.contains(&fold_case(first))
    };
    // Both sides can say their worksheet, and the second one alone can say that of the formula.
    let is_own = || sheet_name(&formula[name]) == sheets.own && !is_sheet();
    if before.has_sheet || is_own() {
        return Some(before);
    }
    if before.corner.is_cell() {
        found.pop();
    }
    None
}

/// The references in a formula of a worksheet, in their order. Returns nothing if it is no
/// formula.
fn references(formula: &str, sheets: SheetNames<'_>) -> Option<Vec<FoundReference>> {
    let bytes = formula.as_bytes();
    let is_in_word = |byte: u8| is_in_name(byte) || byte == b'$';
    let mut found: Vec<FoundReference> = Vec::new();
    let mut before: Option<Before> = None;
    // The last name, which can be that of a worksheet.
    let mut name = 0..0;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'"' | b'\'' => {
                let start = at;
                at = after_quoted(bytes, at)?;
                name = start..at;
                let first = before.take().filter(|_| bytes.get(at) == Some(&b'!'));
                if let Some(first) = first {
                    let place = (formula, name.clone());
                    before = after_sheet(first, place, sheets, &mut found);
                    at += 1;
                }
            }
            b'[' => {
                at = after_bracket(bytes, at)?;
                before = None;
            }
            _ if is_in_word(byte) => {
                let start = at;
                let length = bytes[at..].iter().position(|&byte| !is_in_word(byte));
                at = length.map_or(bytes.len(), |length| at + length);
                let previous = start.checked_sub(1).map(|previous| bytes[previous]);
                let first = before.take();
                // This is a function, a worksheet or a table. After a bracket, it is one of
                // another file, and after a number sign an error.
                let is_name = matches!(bytes.get(at), Some(b'(' | b'!' | b'['))
                    || matches!(previous, Some(b']' | b'#'));
                let corner = Corner::parse(formula, start..at);
                let Some(corner) = corner.filter(|_| !is_name) else {
                    // With the bracket, it is no name in this file.
                    let is_external = previous == Some(b']');
                    name = start - usize::from(is_external)..at;
                    if let Some(first) = first.filter(|_| bytes.get(at) == Some(&b'!')) {
                        let place = (formula, name.clone());
                        before = after_sheet(first, place, sheets, &mut found);
                        at += 1;
                    }
                    continue;
                };
                let has_sheet = previous == Some(b'!') && name.end + 1 == start;
                let is_elsewhere = has_sheet && sheet_name(&formula[name.clone()]) != sheets.own;
                match first {
                    Some(first) if first.corner.goes_with(&corner) => {
                        if first.corner.is_cell() {
                            // It is there as a single one.
                            found.pop();
                        }
                        found.push(FoundReference {
                            first: first.corner,
                            last: Some(corner),
                            is_elsewhere: first.is_elsewhere,
                        });
                        continue;
                    }
                    _ => {}
                }
                if bytes.get(at) == Some(&b':') {
                    before = Corner::parse(formula, start..at).map(|corner| Before {
                        corner,
                        has_sheet,
                        is_elsewhere,
                    });
                    at += 1;
                }
                if corner.is_cell() {
                    found.push(FoundReference {
                        first: corner,
                        last: None,
                        is_elsewhere,
                    });
                }
            }
            _ => {
                at += 1;
                before = None;
            }
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(text: &str) -> CellReference {
        CellReference::parse(text).unwrap()
    }

    /// Parses a formula in a worksheet of a workbook that has a worksheet `Q4` as well.
    fn parse(formula: &str, place: &str, own: &str) -> Option<ParsedFormula> {
        let all = &HashSet::from([own.to_owned(), "q4".to_owned()]);
        ParsedFormula::new(formula.to_owned(), cell(place), SheetNames { own, all })
    }

    fn moved(formula: &str, from: &str, to: &str) -> String {
        parse(formula, from, "own").unwrap().at(cell(to))
    }

    #[test]
    fn references_move_with_their_cell() {
        let all = [
            ("A1+$A1+A$1+$A$1", "B3+$A3+B$1+$A$1"),
            (
                "SUM(A1:B2,C:C,$C:D,1:2,$1:2)",
                "SUM(B3:C4,D:D,$C:E,3:4,$1:4)",
            ),
            ("Sheet!A1&'A1''s'!A1:B$2", "Sheet!B3&'A1''s'!B3:C$2"),
            ("[1]A1!A1+[2]Sheet!A1", "[1]A1!B3+[2]Sheet!B3"),
            ("Jan:Mar!A1", "Jan:Mar!B3"),
            ("Q1:Q4!A1+'Q1:Q4'!A1", "Q1:Q4!B3+'Q1:Q4'!B3"),
            ("A1:INDEX(B:B,4)", "B3:INDEX(C:C,4)"),
            ("A1:Own!B2+A1:'Own'!B2", "B3:Own!C4+B3:'Own'!C4"),
            ("Q1:Dec!A1+Jan:Q4!A1", "Q1:Dec!B3+Jan:Q4!B3"),
            ("Q4:Own!A1+Q4:'Own'!A1", "Q4:Own!B3+Q4:'Own'!B3"),
            ("Q3:Own!A1+$Q$4:Own!A1", "R5:Own!B3+$Q$4:Own!B3"),
            ("Q1!A1:Q1!B2+S!A1:T!B2", "Q1!B3:Q1!C4+S!B3:T!C4"),
            ("'S T'!A1:'S T'!B2", "'S T'!B3:'S T'!C4"),
            ("(A1):B2 C3", "(B3):C4 D5"),
        ];
        for (before, after) in all {
            assert_eq!(moved(before, "A1", "B3"), after);
        }
    }

    #[test]
    fn other_things_stay() {
        let all = [
            r#""A1"&"say ""A1""""#,
            "LOG10(1E5)+1.5E+3+A01+A.B1+A1.B+_A1+XFE1+A1048577+ABCD1",
            "Table1[A1]+Table1[[#This Row],[A1]:[B1]]+T1[A1]",
            "#REF!+#N/A+#DIV/0!+TRUE",
            "{1,2;3,4}",
            "\u{17c}A1+A1\u{17c}",
            "name:other",
        ];
        for formula in all {
            assert_eq!(moved(formula, "A1", "B3"), formula);
        }
    }

    #[test]
    fn after_the_last_cell_comes_the_first_one() {
        assert_eq!(moved("A1+B2", "B2", "A1"), "XFD1048576+A1");
        assert_eq!(moved("XFD1048576", "A1", "B2"), "A1");
    }

    #[test]
    fn a_formula_can_refer_to_a_cell() {
        let refers = |formula: &str, place: &str, to: &str| {
            let formula = parse(formula, "A1", "my sheet").unwrap();
            formula.refers_to(cell(place), cell(to))
        };
        assert!(refers("UPPER(B1)", "A1", "B1"));
        assert!(refers("UPPER(B1)", "A3", "B3"));
        assert!(!refers("UPPER(B1)", "A3", "B1"));
        assert!(refers("UPPER(B$1)", "A3", "B1"));
        assert!(refers("SUM(C9:A1)", "A1", "B5"));
        assert!(refers("SUM(B:C)", "A1", "B5"));
        assert!(refers("SUM(5:5)", "A1", "B5"));
        assert!(!refers("SUM(5:5)", "A2", "B5"));
        assert!(!refers("SUM(Sheet!B1:B5)", "A1", "B1"));
        assert!(refers("SUM('My Sheet'!B1:B5)", "A1", "B1"));
        assert!(refers("SUM('My Sheet'!A1:'My Sheet'!C3)", "A1", "B2"));
        assert!(refers("SUM(A1:'My Sheet'!C3)", "A1", "B2"));
        assert!(!refers("SUM(Sheet!A1:Sheet!C3)", "A1", "B2"));
        assert!(!refers("SUM('[1]My Sheet'!B1:B5)", "A1", "B1"));
        assert!(!refers("[1]Sheet!B1", "A1", "B1"));
        let same_name = parse("[1]s!B1+S!C1+SUM(S!A5:s!C7)", "A1", "s").unwrap();
        assert!(same_name.refers_to(cell("A1"), cell("B6")));
        assert!(!same_name.refers_to(cell("A1"), cell("B1")));
        assert!(same_name.refers_to(cell("A1"), cell("C1")));
    }

    #[test]
    fn what_is_no_formula_is_left_alone() {
        for text in ["", " ", "\"A1", "Table[A1", "'Sheet!A1"] {
            assert!(parse(text, "A1", "s").is_none());
        }
        assert!(parse(&"1+".repeat(5000), "A1", "s").is_none());
    }
}
