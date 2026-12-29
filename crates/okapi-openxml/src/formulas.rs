//! Changes the names of columns, fields and sheets in formulas.
//!
//! The headers of a table are the names of its columns, so a formula with one of them has to
//! change with the translation. Excel does not open a file whose formulas have unknown names.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use crate::ranges::{Area, CellReference, ROWS, fold_case, reference};
use crate::sheet_names::Reference;

/// New names by the [`key`]s of the old ones.
pub(crate) type Renames = HashMap<String, String>;

/// The names in a workbook that change.
#[derive(Debug, Default)]
pub(crate) struct Names {
    /// Those of the columns of each table, by the key of its name.
    pub tables: HashMap<String, Renames>,
    /// Those of the fields of pivot tables, by the key of the name of the worksheet.
    pub pivots: HashMap<String, Vec<PivotNames>>,
    /// Those of the sheets, by the old ones as [`fold_case`] returns them.
    pub sheets: Renames,
    /// The old names of all sheets, also as [`fold_case`] returns them.
    pub all_sheets: HashSet<String>,
    /// How new names of columns are written, as a formula can have the same one many times.
    pub columns: RefCell<HashMap<String, Rc<ColumnName>>>,
}

/// The name of a column in a formula.
#[derive(Debug)]
pub(crate) struct ColumnName {
    /// Alone, as in `Table[Price]`.
    alone: String,
    /// In brackets of its own, as in `Table[[Price]:[Total]]`.
    in_brackets: String,
}

impl ColumnName {
    fn new(name: &str) -> Self {
        let name = decode(name);
        let in_brackets = escape(&name);
        let is_plain = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '_');
        // A name with other characters needs brackets of its own.
        let alone = match name.chars().all(is_plain) {
            true => name,
            false => format!("[{in_brackets}]"),
        };
        Self { alone, in_brackets }
    }
}

/// The names of the fields in a pivot table.
#[derive(Debug)]
pub(crate) struct PivotNames {
    pub area: Area,
    /// Those of the fields with values, which count before the others.
    pub data: Renames,
    /// Many pivot tables can have the same ones.
    pub fields: Rc<Renames>,
}

/// Longer ones than this stay as they are. Excel allows 8,192 characters.
const MAX_LENGTH: usize = 100_000;

const PIVOT_DATA: &str = "GETPIVOTDATA";

/// The place of a pivot table in a formula is not longer than this. The name of a worksheet has
/// 31 characters.
const MAX_PLACE: usize = 500;

/// Whether there can be names of columns or fields in the XML of a formula.
pub(crate) fn can_have_names(formula: &str) -> bool {
    let formula = formula.as_bytes();
    let is_function = |name: &[u8]| name.eq_ignore_ascii_case(PIVOT_DATA.as_bytes());
    formula.contains(&b'[') || formula.windows(PIVOT_DATA.len()).any(is_function)
}

/// What names are compared by. They do not distinguish upper and lower case.
pub(crate) fn key(name: &str) -> String {
    fold_case(&decode(name))
}

/// A text with the characters that it has as `_x000a_`.
pub(crate) fn decode(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("_x") {
        let (before, code) = rest.split_at(at);
        decoded.push_str(before);
        let digits = code.get(2..6).filter(|_| code[6..].starts_with('_'));
        let digits = digits.filter(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit()));
        let number = digits.and_then(|digits| u32::from_str_radix(digits, 16).ok());
        match number.and_then(char::from_u32) {
            Some(character) => {
                decoded.push(character);
                rest = &code[7..];
            }
            None => {
                decoded.push_str("_x");
                rest = &code[2..];
            }
        }
    }
    decoded + rest
}

impl Names {
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty() && self.pivots.is_empty() && self.sheets.is_empty()
    }

    /// The formula with the new names, or nothing if it has none of them. `sheet` is the name
    /// of the worksheet that it is in, and `table` that of the table.
    pub fn rename(&self, formula: &str, sheet: &str, table: Option<&str>) -> Option<String> {
        if formula.len() > MAX_LENGTH {
            return None;
        }
        let bytes = formula.as_bytes();
        let mut edits: Vec<(Range<usize>, String)> = Vec::new();
        // For each bracket that is open, where the arguments start if it is that of a function
        // with fields.
        let mut open: Vec<Option<Vec<usize>>> = Vec::new();
        // Where the name that ends here starts, and where the last quotes are.
        let mut word = 0;
        let mut quoted = 0..0;
        let mut at = 0;
        while let Some(&byte) = bytes.get(at) {
            match byte {
                b'"' | b'\'' => {
                    let start = at;
                    at = after_quoted(bytes, at)?;
                    word = at;
                    quoted = start..at;
                }
                b'!' => {
                    let name = match word < at {
                        true => word..at,
                        false if quoted.end == at && bytes[quoted.start] == b'\'' => quoted.clone(),
                        false => at..at,
                    };
                    edits.extend(self.rename_sheets(formula, name));
                    at += 1;
                    word = at;
                }
                b'[' => {
                    let end = after_bracket(bytes, at)?;
                    // A table after the name of a file or a worksheet is none of these.
                    let before = word.checked_sub(1).map(|before| bytes[before]);
                    // Neither is the number of another file, as in `[1]Sheet!A1`.
                    let after = bytes.get(end).copied();
                    let is_file =
                        after.is_some_and(|after| is_in_name(after) || b"!'".contains(&after));
                    let table = match &formula[word..at] {
                        "" => table.filter(|_| before != Some(b'!') && !is_file).map(key),
                        name => (!matches!(before, Some(b'!' | b']'))).then(|| key(name)),
                    };
                    if let Some(columns) = table.and_then(|table| self.tables.get(&table)) {
                        self.rename_columns(formula, at + 1..end - 1, columns, &mut edits);
                    }
                    at = end;
                    word = at;
                }
                b'(' | b'{' => {
                    let has_fields = !self.pivots.is_empty()
                        && byte == b'('
                        && formula[word..at].eq_ignore_ascii_case(PIVOT_DATA);
                    at += 1;
                    open.push(has_fields.then(|| vec![at]));
                    word = at;
                }
                b')' | b'}' => {
                    if let Some(arguments) = open.pop().flatten() {
                        self.rename_fields(formula, &arguments, at, sheet, &mut edits);
                    }
                    at += 1;
                    word = at;
                }
                _ => {
                    at += 1;
                    if byte == b','
                        && let Some(Some(arguments)) = open.last_mut()
                    {
                        arguments.push(at);
                    }
                    if !is_in_name(byte) {
                        word = at;
                    }
                }
            }
        }
        if edits.is_empty() {
            return None;
        }
        edits.sort_by_key(|(range, _)| range.start);
        let mut renamed = String::with_capacity(formula.len());
        let mut last = 0;
        for (range, name) in edits {
            renamed.push_str(&formula[last..range.start]);
            renamed.push_str(&name);
            last = range.end;
        }
        Some(renamed + &formula[last..])
    }

    /// Changes the name of a sheet before a `!`, or the two of `First:Last!A1`.
    fn rename_sheets(&self, formula: &str, name: Range<usize>) -> Option<(Range<usize>, String)> {
        if self.sheets.is_empty() || name.is_empty() {
            return None;
        }
        let new_name = |name: &str| self.sheets.get(&fold_case(name));
        let bytes = formula.as_bytes();
        let before = |at: usize| at.checked_sub(1).map(|before| bytes[before]);
        let content = &formula[name.clone()];
        let (range, first, last) = if let Some(content) = content.strip_prefix('\'') {
            let content = content.strip_suffix('\'')?.replace("''", "'");
            match content.split_once(':') {
                Some((first, last)) => (name, Some(first.to_owned()), last.to_owned()),
                None => (name, None, content),
            }
        } else if before(name.start) == Some(b':') {
            let end = name.start - 1;
            let is_outside = |byte: &u8| !is_in_name(*byte);
            let start = bytes[..end].iter().rposition(is_outside);
            let start = start.map_or(0, |start| start + 1);
            let first = &formula[start..end];
            match before(start) {
                // Before it are columns of a table, a cell, or the name of one.
                _ if first.is_empty() => (name, None, content.to_owned()),
                Some(b']') => return None,
                Some(b'!' | b'$' | b'\'') => (name, None, content.to_owned()),
                _ if !self.is_first_sheet(first) => (name, None, content.to_owned()),
                _ => (start..name.end, Some(first.to_owned()), content.to_owned()),
            }
        } else {
            (name, None, content.to_owned())
        };
        // This is the sheet of another file or program, or an error such as `#REF!`.
        let is_other = matches!(before(range.start), Some(b']' | b'|' | b'#'))
            || formula[..range.end].ends_with("#DIV/0");
        if is_other || last.contains(']') || first.as_ref().is_some_and(|first| first.contains(']'))
        {
            return None;
        }
        let new_last = new_name(&last);
        let Some(first) = first else {
            return Some((range, quote(new_last?)));
        };
        let new_first = new_name(&first);
        if new_first.is_none() && new_last.is_none() {
            return None;
        }
        let first = new_first.unwrap_or(&first);
        let last = new_last.unwrap_or(&last);
        Some((range, quote(&format!("{first}:{last}"))))
    }

    /// Whether this is the name of a sheet in `First:Last!A1`, and not a cell, a row or a name of
    /// a cell. A sheet with a name like one of the first two has quotes, though some programs
    /// leave them out for `Q01`, which is no cell. Letters alone can be a column, but in
    /// `Jan:Dec!A1` they are a sheet if there is one.
    fn is_first_sheet(&self, name: &str) -> bool {
        let row = name.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let is_cell = !row.starts_with('0')
            && CellReference::parse(name).is_some_and(|cell| cell.row <= ROWS);
        !is_cell
            && !name.bytes().all(|byte| byte.is_ascii_digit())
            && self.all_sheets.contains(&fold_case(name))
    }

    /// Changes the names of sheets in something else that refers to them.
    pub fn rename_reference(&self, text: &str, reference: Reference) -> Option<String> {
        let new_name = |name: &str| self.sheets.get(&fold_case(name));
        match reference {
            Reference::Formula => self.rename(text, "", None),
            Reference::Name => new_name(text).cloned(),
            Reference::Place => {
                let (sheet, cell) = text.rsplit_once('!')?;
                let quoted = sheet
                    .strip_prefix('\'')
                    .and_then(|name| name.strip_suffix('\''));
                let name = match quoted {
                    Some(name) => new_name(&name.replace("''", "'")),
                    None => new_name(sheet),
                };
                Some(format!("{}!{cell}", quote(name?)))
            }
            Reference::Link => {
                let place = decode_link(text.strip_prefix('#')?);
                let place = self.rename_reference(&place, Reference::Place)?;
                Some(format!("#{}", encode_link(&place)))
            }
            Reference::Pivot => {
                if text.starts_with('\'') {
                    // The quotes are around the file and the sheet.
                    let end = after_quoted(text.as_bytes(), 0)?;
                    let pivot = text[end..].strip_prefix('!')?;
                    let place = text[1..end - 1].replace("''", "'");
                    let (file, sheet) = place.split_at(place.rfind(']').map_or(0, |end| end + 1));
                    let place = format!("{file}{}", new_name(sheet)?);
                    return Some(format!("{}!{pivot}", quote(&place)));
                }
                // Excel has no quotes here, whatever is in the name.
                let start = match text.strip_prefix('[') {
                    Some(file) => file.find(']')? + 2,
                    None => 0,
                };
                let ends = text[start..].match_indices('!').map(|(end, _)| start + end);
                let ends = ends.take_while(|end| end - start <= MAX_PLACE);
                let is_sheet = |end: &usize| {
                    let name = fold_case(&text[start..*end]);
                    self.all_sheets.contains(&name)
                };
                let end = ends.filter(is_sheet).last()?;
                let new = new_name(&text[start..end])?;
                Some(format!("{}{new}{}", &text[..start], &text[end..]))
            }
        }
    }

    /// Changes the fields in the arguments of `GETPIVOTDATA`: the first one, and every other
    /// one after the place of the pivot table. The arguments start at `starts`, and the last one
    /// ends at `end`.
    fn rename_fields(
        &self,
        formula: &str,
        starts: &[usize],
        end: usize,
        sheet: &str,
        edits: &mut Vec<(Range<usize>, String)>,
    ) {
        // There is a comma before each of the next ones.
        let ends = starts[1..].iter().map(|start| start - 1).chain([end]);
        let arguments = || {
            starts
                .iter()
                .zip(ends.clone())
                .map(|(start, end)| *start..end)
        };
        let trimmed = |range: Range<usize>| {
            let text = &formula[range.clone()];
            let start = range.start + text.len() - text.trim_start().len();
            start..start + text.trim().len()
        };
        let place = arguments().nth(1).map(trimmed);
        let place = place.filter(|place| place.len() <= MAX_PLACE);
        let Some((named, area)) = place.and_then(|place| reference(&formula[place])) else {
            return;
        };
        let sheet = key(if named.is_empty() { sheet } else { &named });
        let mut pivots = self.pivots.get(&sheet).into_iter().flatten();
        let Some(pivot) = pivots.find(|pivot| pivot.area.contains(area.first)) else {
            return;
        };
        for (number, argument) in arguments().enumerate() {
            if number % 2 == 1 {
                continue;
            }
            let argument = trimmed(argument);
            let text = formula[argument.clone()].strip_prefix('"');
            let Some(text) = text.and_then(|text| text.strip_suffix('"')) else {
                continue;
            };
            // It can also be computed from several texts.
            if after_quoted(formula.as_bytes(), argument.start) != Some(argument.end) {
                continue;
            }
            let old = key(&text.replace("\"\"", "\""));
            if let Some(name) = pivot.data.get(&old).or_else(|| pivot.fields.get(&old)) {
                let name = decode(name).replace('"', "\"\"");
                edits.push((argument, format!("\"{name}\"")));
            }
        }
    }

    /// Changes the columns in the brackets after the name of a table: one, such as `Price`, or
    /// several of `[#This Row],[Price]:[Total]`.
    fn rename_columns(
        &self,
        formula: &str,
        range: Range<usize>,
        columns: &Renames,
        edits: &mut Vec<(Range<usize>, String)>,
    ) {
        let new_name = |name: &str| match name.starts_with('#') {
            true => None,
            false => Some(self.column(columns.get(&key(&unescape(name)))?)),
        };
        let content = &formula[range.clone()];
        if let Some(name) = content.trim_start().strip_prefix('@') {
            // The column in this row. Excel writes that in another way in files.
            let start = range.end - name.len();
            if !name.trim_start().starts_with('[') {
                if let Some(name) = new_name(name.trim()) {
                    edits.push((start..range.end, format!("[{}]", name.in_brackets)));
                }
                return;
            }
        } else if !content.trim_start().starts_with('[') {
            if let Some(name) = new_name(content) {
                edits.push((range, name.alone.clone()));
            }
            return;
        }
        let bytes = &formula.as_bytes()[..range.end];
        let mut at = range.start;
        while let Some(next) = bytes[at..].iter().position(|&byte| byte == b'[') {
            let start = at + next;
            let Some(end) = after_bracket(bytes, start) else {
                return;
            };
            let name = start + 1..end - 1;
            if let Some(new) = new_name(&formula[name.clone()]) {
                edits.push((name, new.in_brackets.clone()));
            }
            at = end;
        }
    }

    fn column(&self, name: &str) -> Rc<ColumnName> {
        let mut columns = self.columns.borrow_mut();
        if let Some(column) = columns.get(name) {
            return Rc::clone(column);
        }
        let column = Rc::new(ColumnName::new(name));
        columns.insert(name.to_owned(), Rc::clone(&column));
        column
    }
}

/// The name of a sheet as it can be in every formula.
fn quote(name: &str) -> String {
    format!("'{}'", name.replace('\'', "''"))
}

/// The address of a link with the characters that it has as `%20`.
fn decode_link(address: &str) -> Cow<'_, str> {
    if !address.contains('%') {
        return address.into();
    }
    let mut bytes = Vec::with_capacity(address.len());
    let mut rest = address.as_bytes();
    while let [first, after @ ..] = rest {
        let digits = after.get(..2).filter(|_| *first == b'%');
        let digits = digits.and_then(|digits| str::from_utf8(digits).ok());
        let digits = digits.filter(|digits| digits.bytes().all(|b| b.is_ascii_hexdigit()));
        let byte = digits.and_then(|digits| u8::from_str_radix(digits, 16).ok());
        bytes.push(byte.unwrap_or(*first));
        rest = if byte.is_some() { &after[2..] } else { after };
    }
    match String::from_utf8(bytes) {
        Ok(decoded) => decoded.into(),
        Err(_) => address.into(),
    }
}

/// An address without the characters that it cannot have.
fn encode_link(address: &str) -> String {
    let mut encoded = String::with_capacity(address.len());
    for character in address.chars() {
        match character {
            '\0'..=' ' | '"' | '%' | '<' | '>' | '\\' | '^' | '`' | '{' | '|' | '}' | '#' => {
                encoded.push_str(&format!("%{:02X}", character as u32));
            }
            _ => encoded.push(character),
        }
    }
    encoded
}

/// The place after the text in quotes that starts at `at`. A quote in it is there twice.
pub(crate) fn after_quoted(formula: &[u8], at: usize) -> Option<usize> {
    let quote = formula[at];
    let mut at = at + 1;
    loop {
        at += 1 + formula.get(at..)?.iter().position(|&byte| byte == quote)?;
        if formula.get(at) != Some(&quote) {
            return Some(at);
        }
        at += 1;
    }
}

/// The place after the bracket that closes the one at `at`.
pub(crate) fn after_bracket(formula: &[u8], at: usize) -> Option<usize> {
    let mut depth = 0;
    let mut at = at;
    loop {
        match formula.get(at)? {
            b'\'' => at += 1,
            b'[' => depth += 1,
            b']' => depth -= 1,
            _ => {}
        }
        at += 1;
        if depth == 0 {
            return Some(at);
        }
    }
}

/// Whether a name of a function or a table can have this, or a part of this character.
pub(crate) fn is_in_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"_.\\?".contains(&byte) || byte >= 0x80
}

/// These have a quote before them in the name of a column.
fn escape(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len());
    for character in name.chars() {
        if "[]#'@".contains(character) {
            escaped.push('\'');
        }
        escaped.push(character);
    }
    escaped
}

fn unescape(name: &str) -> String {
    let mut characters = name.chars();
    let mut unescaped = String::with_capacity(name.len());
    while let Some(character) = characters.next() {
        unescaped.extend(match character {
            '\'' => characters.next(),
            _ => Some(character),
        });
    }
    unescaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn renames(names: &[(&str, &str)]) -> Renames {
        let names = names.iter();
        names
            .map(|(old, new)| (key(old), (*new).to_owned()))
            .collect()
    }

    fn names() -> Names {
        let table = [
            ("Price", "Cena"),
            ("Unit #", "Nr [szt.]"),
            ("Two_x000a_lines", "Dwie\nlinie"),
        ];
        let fields = [
            ("Region", "Region \"A\""),
            ("sum of price", "no"),
            ("a\"&\"b", "ab"),
        ];
        let pivot = |sheet: &str, field: &str| {
            let names = PivotNames {
                area: Area::parse("A3:C9").unwrap(),
                data: renames(&[("Sum of Price", field)]),
                fields: Rc::new(renames(&fields)),
            };
            (sheet.to_owned(), vec![names])
        };
        Names {
            tables: [("sales".to_owned(), renames(&table))].into(),
            pivots: [pivot("my data", "Suma"), pivot("other", "Razem")].into(),
            ..Names::default()
        }
    }

    #[test]
    fn columns_are_renamed() {
        let names = names();
        for (old, new) in [
            ("SUM(Sales[Price])*2", "SUM(Sales[Cena])*2"),
            ("sales[PRICE]", "sales[Cena]"),
            ("Sales[Unit '#]", "Sales[[Nr '[szt.']]]"),
            (
                "Sales[[#This Row],[Price]]-Sales[[#Totals],[Unit '#]:[Price]]",
                "Sales[[#This Row],[Cena]]-Sales[[#Totals],[Nr '[szt.']]:[Cena]]",
            ),
            ("Sales[@Price]", "Sales[@[Cena]]"),
            ("Sales[ @ Price ]", "Sales[ @[Cena]]"),
            ("Sales[@ [Price]]", "Sales[@ [Cena]]"),
            ("Sales[@[Price]:[Unit '#]]", "Sales[@[Cena]:[Nr '[szt.']]]"),
            ("Sales[Two\nlines]", "Sales[[Dwie\nlinie]]"),
            (
                "Sales[ [Price] ]&\"Sales[Price]\"",
                "Sales[ [Cena] ]&\"Sales[Price]\"",
            ),
            (
                "IF(A1=\"\"\"\",'It''s'!B1,Sales[Price])",
                "IF(A1=\"\"\"\",'It''s'!B1,Sales[Cena])",
            ),
        ] {
            assert_eq!(names.rename(old, "", None).as_deref(), Some(new), "{old}");
        }
        for formula in [
            "A1+B2",
            "Sales[#All]",
            "Sales[Other]",
            "Others[Price]",
            "[1]!Sales[Price]",
            "Book.xlsx!Sales[Price]",
            "[1]Sheet!A1",
            "\"Sales[Price]\"",
            "Sales[Price",
            "Sales[[Price]",
            "[Price]",
            "Sales[Price]&\"",
            "Sales['",
        ] {
            assert_eq!(names.rename(formula, "", None), None, "{formula}");
        }
        let own = "[Price]+Other[Price]+[Price]Sheet!A1+[price]!Name";
        let own = names.rename(own, "", Some("Sales"));
        let expected = "[Cena]+Other[Price]+[Price]Sheet!A1+[price]!Name";
        assert_eq!(own.as_deref(), Some(expected));
    }

    #[test]
    fn sheets_are_renamed() {
        let sheets = [
            ("Data", "It's data"),
            ("My sheet", "Moje & twoje"),
            ("Q1", "K1"),
            ("Żółw", "Turtle"),
            ("0", "Zero"),
            ("A!B", "C!D"),
            ("Jan", "Sty"),
            ("Dec", "Gru"),
        ];
        let sheets = sheets.map(|(old, new)| (fold_case(old), new.to_owned()));
        let others = ["First", "Last", "A", "B", "FY20260101", "Q01"].map(fold_case);
        let all = sheets.iter().map(|(old, _)| old.clone()).chain(others);
        let names = Names {
            all_sheets: all.collect(),
            sheets: sheets.into(),
            ..names()
        };
        for (old, new) in [
            ("Data!A1", "'It''s data'!A1"),
            (
                "SUM(DATA!$A$1:Data!B2)",
                "SUM('It''s data'!$A$1:'It''s data'!B2)",
            ),
            ("'my SHEET'!A1&\"Data!A1\"", "'Moje & twoje'!A1&\"Data!A1\""),
            ("-ŻÓŁW!A1", "-'Turtle'!A1"),
            ("Data!A1+Sales[Price]", "'It''s data'!A1+Sales[Cena]"),
            ("SUM(Data:Last!A1)", "SUM('It''s data:Last'!A1)"),
            ("SUM(First:Data!A1)", "SUM('First:It''s data'!A1)"),
            (
                "SUM('Data:My sheet'!A1)",
                "SUM('It''s data:Moje & twoje'!A1)",
            ),
            ("A1:Data!B2", "A1:'It''s data'!B2"),
            ("Other!A1:Data!B2", "Other!A1:'It''s data'!B2"),
            ("Q1!Q1", "'K1'!Q1"),
            ("'0'!A1/0", "'Zero'!A1/0"),
            ("Sales[Price]:Data!B2", "Sales[Cena]:'It''s data'!B2"),
            ("Start:Data!B2", "Start:'It''s data'!B2"),
            ("C:Data!D", "C:'It''s data'!D"),
            ("1:Data!2", "1:'It''s data'!2"),
            ("SUM(Jan:Dec!B2)", "SUM('Sty:Gru'!B2)"),
            ("SUM(jan:B!B2)", "SUM('Sty:B'!B2)"),
            ("SUM(B:Dec!B2)", "SUM('B:Gru'!B2)"),
            ("SUM(FY20260101:Dec!B2)", "SUM('FY20260101:Gru'!B2)"),
            ("SUM(Q01:Dec!B2)", "SUM('Q01:Gru'!B2)"),
        ] {
            assert_eq!(names.rename(old, "", None).as_deref(), Some(new), "{old}");
        }
        for formula in [
            "Data",
            "Other!A1",
            "[1]Data!A1",
            "'[1]Data'!A1",
            "'C:\\[Book.xlsx]Data'!A1",
            "[1]Data:Q1!A1",
            "#REF!A1",
            "MyData!A1",
            "!A1",
            "IFERROR(1/0,#DIV/0!)",
            "Excel|Data!A1",
        ] {
            assert_eq!(names.rename(formula, "", None), None, "{formula}");
        }

        for (reference, old, new) in [
            (Reference::Place, "Data!A1", Some("'It''s data'!A1")),
            (Reference::Place, "My sheet!A1", Some("'Moje & twoje'!A1")),
            (Reference::Place, "'My sheet'!A1", Some("'Moje & twoje'!A1")),
            (Reference::Place, "Data", None),
            (Reference::Name, "data", Some("It's data")),
            (Reference::Name, "Data!A1", None),
            (
                Reference::Link,
                "#'My%20sheet'!A1",
                Some("#'Moje%20&%20twoje'!A1"),
            ),
            (
                Reference::Link,
                "#%C5%BB%C3%B3%C5%82w!A1",
                Some("#'Turtle'!A1"),
            ),
            (Reference::Link, "sheet1.xml", None),
            (
                Reference::Pivot,
                "[a.xlsx]Data!P1",
                Some("[a.xlsx]It's data!P1"),
            ),
            (
                Reference::Pivot,
                "'[a.xlsx]Data'!P1",
                Some("'[a.xlsx]It''s data'!P1"),
            ),
            (Reference::Pivot, "Q1!P1", Some("K1!P1")),
            (Reference::Pivot, "'My sheet'!P1", Some("'Moje & twoje'!P1")),
            (
                Reference::Pivot,
                "[a!.xlsx]A!B!P!1",
                Some("[a!.xlsx]C!D!P!1"),
            ),
            (
                Reference::Pivot,
                "'[a.xlsx]A!B'!P]!1",
                Some("'[a.xlsx]C!D'!P]!1"),
            ),
            (Reference::Pivot, "B!P!1", None),
            (Reference::Pivot, "'My sheet", None),
            (Reference::Pivot, "[a.xlsx!P1", None),
        ] {
            let renamed = names.rename_reference(old, reference);
            assert_eq!(renamed.as_deref(), new, "{old}");
        }
    }

    #[test]
    fn fields_of_pivot_tables_are_renamed() {
        let names = names();
        for (old, new) in [
            (
                "GETPIVOTDATA(\"Sum of Price\",$A$3)",
                "GETPIVOTDATA(\"Suma\",$A$3)",
            ),
            (
                "1+getpivotdata( \"sum of price\" ,Other!B4,\"Region\",\"Region\")",
                "1+getpivotdata( \"Razem\" ,Other!B4,\"Region \"\"A\"\"\",\"Region\")",
            ),
            (
                "GETPIVOTDATA(\"Region\",'My data'!$A$3,\"Region\",MAX(Sales[Price],1))",
                "GETPIVOTDATA(\"Region \"\"A\"\"\",'My data'!$A$3,\"Region \"\"A\"\"\",MAX(Sales[Cena],1))",
            ),
        ] {
            assert_eq!(names.rename(old, "My Data", None).as_deref(), Some(new));
        }
        for formula in [
            "GETPIVOTDATA(\"Sum of Price\",$A$1)",
            "GETPIVOTDATA(\"Sum of Price\",Third!$A$3)",
            "GETPIVOTDATA(\"Sum of Price\")",
            "GETPIVOTDATA(\"Sum of Price\",$A$3",
            "GETPIVOTDATA(A1,$A$3)",
            "GETPIVOTDATA(\"A\"&\"B\",$A$3)",
            "GETPIVOTDATA({\"Region\",$A$3})",
            "OTHER(\"Sum of Price\",$A$3)",
        ] {
            assert_eq!(names.rename(formula, "My Data", None), None, "{formula}");
        }
    }

    #[test]
    fn functions_can_be_in_each_other() {
        let names = names();
        let call = "GETPIVOTDATA(\"Region\",$A$3,";
        let new = "GETPIVOTDATA(\"Region \"\"A\"\"\",$A$3,";
        let formula = |call: &str| call.repeat(3_000) + "1" + &")".repeat(3_000);
        let renamed = names.rename(&formula(call), "other", None);
        assert!(renamed == Some(formula(new)));
        // Without their ends, none of them has arguments.
        assert_eq!(names.rename(&call.repeat(3_000), "other", None), None);
        let renamed = names.rename(&(call.to_owned() + &formula(call)), "other", None);
        assert!(renamed == Some(call.to_owned() + &formula(new)));
    }

    #[test]
    fn characters_are_decoded() {
        assert_eq!(decode("a_x000a_b_x0041__x"), "a\nbA_x");
        assert_eq!(
            decode("_x00_x000D_ _xZZZZ_ _x12é4_"),
            "_x00\r _xZZZZ_ _x12é4_"
        );
    }

    #[test]
    fn formulas_with_names_are_found() {
        for formula in ["T[A]", "getPivotData(1)"] {
            assert!(can_have_names(formula));
        }
        assert!(!can_have_names("SUM(A1:B2)"));
    }
}
