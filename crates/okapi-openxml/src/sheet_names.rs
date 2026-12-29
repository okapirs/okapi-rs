//! The names of sheets, and what refers to them.
//!
//! Excel changes formulas, charts, links and so on with the name of a sheet. A merge has to do
//! the same, as Excel does not open a file with a formula for a sheet that is not there.

use std::collections::{HashMap, HashSet};

use okapi_core::{
    Edits, IssueKind, MergeIssue, MergeReport, ResourceId, TextFragment, TextUnit, Translations,
};

use crate::document::{edited, malformed, part_id};
use crate::formulas::{Names, Renames};
use crate::merge::{escape_attribute, escape_text, is_forbidden};
use crate::package::{Package, PackageError, Part};
use crate::parser::characters_in;
use crate::ranges::fold_case;
use crate::symbols::{Namespace, Symbols};
use crate::tokens::{Kind, Tokens};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, PackageError>;

/// How something refers to a sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reference {
    /// In a formula.
    Formula,
    /// With a cell or a name after it, as in `My sheet!A1`. Quotes around the name can be missing.
    Place,
    /// With a `#` in front, in the address of a link.
    Link,
    /// In the name of a pivot table, such as `[Book.xlsx]Sheet1!PivotTable1`.
    Pivot,
    /// By its name alone.
    Name,
}

/// The attributes that refer to sheets, and the elements they are in.
pub(crate) const ATTRIBUTES: [(&str, &str, Reference); 14] = [
    ("hyperlink", "location", Reference::Place),
    ("cfvo", "val", Reference::Formula),
    ("controlPr", "linkedCell", Reference::Formula),
    ("controlPr", "listFillRange", Reference::Formula),
    ("dataRef", "sheet", Reference::Name),
    ("sp", "textlink", Reference::Formula),
    ("cameraTool", "cellRange", Reference::Formula),
    ("worksheetSource", "sheet", Reference::Name),
    ("rangeSet", "sheet", Reference::Name),
    ("formControlPr", "fmlaLink", Reference::Formula),
    ("formControlPr", "fmlaRange", Reference::Formula),
    ("formControlPr", "fmlaGroup", Reference::Formula),
    ("formControlPr", "fmlaTxbx", Reference::Formula),
    ("Relationship", "Target", Reference::Link),
];

/// Whether an element with a relationship is about a sheet of another document.
fn can_be_about_another(element: &str) -> bool {
    matches!(
        element,
        "hyperlink" | "dataRef" | "worksheetSource" | "rangeSet"
    )
}

/// The elements whose content does. The parent of a name says whether it is that of a pivot table.
fn reference_in(tokens: &Tokens<'_>, start: usize) -> Option<Reference> {
    match tokens.local(start) {
        "f" | "nf" | "sqref" | "FmlaLink" | "FmlaRange" | "FmlaGroup" | "FmlaTxbx" | "FmlaPict" => {
            Some(Reference::Formula)
        }
        "name" if start > 0 => {
            let before = (0..start)
                .rev()
                .find(|&token| tokens.kind(token) == Kind::Start);
            let is_pivot = before.is_some_and(|before| tokens.local(before) == "pivotSource");
            is_pivot.then_some(Reference::Pivot)
        }
        _ => None,
    }
}

/// Whether a part other than a worksheet can refer to sheets. The workbook and tables are
/// written elsewhere.
fn can_refer(part: &str, content_type: &str) -> bool {
    let Some(kind) = content_type.strip_prefix("application/vnd.") else {
        return false;
    };
    let is_known = matches!(
        kind,
        "openxmlformats-officedocument.drawing+xml"
            | "openxmlformats-officedocument.drawingml.chart+xml"
            | "openxmlformats-officedocument.drawingml.chartshapes+xml"
            | "openxmlformats-officedocument.spreadsheetml.pivotCacheDefinition+xml"
            | "openxmlformats-officedocument.vmlDrawing"
            | "openxmlformats-package.relationships+xml"
            | "ms-office.chartex+xml"
            | "ms-excel.controlproperties+xml"
            | "ms-excel.macrosheet+xml"
            | "ms-excel.intlmacrosheet+xml"
    );
    // Others can have such a type by mistake.
    is_known
        && [".xml", ".rels", ".vml"]
            .iter()
            .any(|end| part.ends_with(end))
}

/// A sheet in the workbook.
struct Listed {
    name: String,
    /// The unit with the name, if it is to be translated.
    unit: Option<TextUnit<'static>>,
}

fn listed(
    tokens: &Tokens<'_>,
    id: &str,
    with_hidden: bool,
) -> std::result::Result<Vec<Listed>, XmlError> {
    let mut sheets = Vec::new();
    let mut number = 0;
    for tag in sheets_in(tokens) {
        let name = tokens.attribute(tag, Namespace::NONE, "name")?;
        let name = name.unwrap_or_default().into_owned();
        let state = tokens.attribute(tag, Namespace::NONE, "state")?;
        let is_wanted = !name.is_empty() && (with_hidden || state.as_deref() != Some("hidden"));
        let unit = is_wanted.then(|| {
            number += 1;
            let id = ResourceId::named(format!("{id}-tu{number}"));
            TextUnit {
                preserve_whitespace: false,
                ..TextUnit::new(id, TextFragment::plain(name.clone()), tokens.span(tag))
            }
        });
        sheets.push(Listed { name, unit });
    }
    Ok(sheets)
}

/// The elements for the sheets in a workbook. An extension can have others with their name.
pub(crate) fn sheets_in(tokens: &Tokens<'_>) -> impl Iterator<Item = usize> {
    let is_start = |&token: &usize| tokens.kind(token) == Kind::Start;
    let root = (0..tokens.len()).find(is_start).unwrap_or_default();
    (root + 1..tokens.len()).filter(move |&token| {
        tokens.starts(token, "sheet") && tokens.namespace(token) == tokens.namespace(root)
    })
}

fn read(package: &Package<'_>, with_hidden: bool) -> Result<Vec<Listed>> {
    let main = package.main_part();
    let xml = package.read(main)?.text;
    let tokens = Tokens::new(&xml, &mut Symbols::default());
    let sheets = tokens.and_then(|tokens| listed(&tokens, &part_id(main), with_hidden));
    sheets.map_err(|error| malformed(main, &xml, error))
}

/// Calls `sink` with a unit for the name of each sheet, those of hidden ones only if they are
/// wanted.
pub(crate) fn extract(
    package: &Package<'_>,
    with_hidden: bool,
    sink: &mut dyn FnMut(TextUnit<'_>),
) -> Result<()> {
    let sheets = read(package, with_hidden)?.into_iter();
    sheets.filter_map(|sheet| sheet.unit).for_each(sink);
    Ok(())
}

/// The new names of the sheets, or nothing for those that stay, in their order.
pub(crate) fn translate(
    package: &Package<'_>,
    with_hidden: bool,
    translations: &Translations,
    report: &mut MergeReport,
) -> Result<Vec<(String, Option<String>)>> {
    let sheets = read(package, with_hidden)?;
    let mut taken = HashSet::new();
    let mut wanted = Vec::new();
    for (sheet, Listed { name, unit }) in sheets.iter().enumerate() {
        let target = unit.as_ref().and_then(|unit| {
            let (target, _) = translations.target_of(unit, report)?;
            let mut report_issue = |kind| {
                let unit = unit.id.clone();
                report.issues.push(MergeIssue { unit, kind });
            };
            if target.text.contains(is_forbidden) {
                report_issue(IssueKind::LostCharacters);
            }
            let text = target.text.replace(is_forbidden, "");
            let is_valid = can_be_name(&text);
            if !is_valid {
                report_issue(IssueKind::NotWritten);
            }
            Some((unit, text)).filter(|_| is_valid)
        });
        match target {
            Some((unit, target)) => wanted.push((sheet, unit, target)),
            None => {
                taken.insert(fold_case(name));
            }
        }
    }
    // A name that does not change is not the one that gets a number.
    wanted.sort_by_key(|(sheet, _, target)| fold_case(target) != fold_case(&sheets[*sheet].name));
    let mut new = vec![None; sheets.len()];
    // The last number for names that start like this one, so that many equal names are quick.
    let mut numbers = HashMap::new();
    for (sheet, unit, target) in wanted {
        let mut name = target.clone();
        let start = fold_case(&shortened(&target, MAX_NAME - 6));
        while !taken.insert(fold_case(&name)) {
            let number = numbers.entry(start.clone()).or_insert(1);
            *number += 1;
            let number = number.to_string();
            name = shortened(&target, MAX_NAME - number.len()) + &number;
        }
        if name != target {
            let unit = unit.id.clone();
            let kind = IssueKind::NumberAdded;
            report.issues.push(MergeIssue { unit, kind });
        }
        new[sheet] = Some(name);
    }
    Ok(sheets
        .iter()
        .map(|sheet| sheet.name.clone())
        .zip(new)
        .collect())
}

/// The new names by the folded old ones. Of two sheets with the same name, formulas mean the
/// first one.
pub(crate) fn renames(sheets: &[(String, Option<String>)]) -> Renames {
    let mut known = HashSet::new();
    let sheets = sheets.iter().map(|(old, new)| (fold_case(old), new));
    let first = sheets.filter(|(old, _)| known.insert(old.clone()));
    first
        .filter_map(|(old, new)| Some((old, new.clone()?)))
        .collect()
}

/// Excel allows so many characters in the name of a sheet.
const MAX_NAME: usize = 31;

/// Whether Excel allows a sheet to have a name.
fn can_be_name(name: &str) -> bool {
    let is_reserved = fold_case(name) == "history";
    !name.trim().is_empty()
        && name.encode_utf16().count() <= MAX_NAME
        && !name.contains(|c: char| ":\\/?*[]".contains(c) || c.is_control())
        && !name.starts_with('\'')
        && !name.ends_with('\'')
        && !is_reserved
}

/// The start of a name, up to `size` characters as Excel counts them.
fn shortened(name: &str, size: usize) -> String {
    let mut length = 0;
    let characters = name.chars().take_while(|character| {
        length += character.len_utf16();
        length <= size
    });
    characters.collect()
}

/// Changes the names of the sheets in what else a workbook has: charts, shapes, links, controls
/// and the data of pivot tables. `changed` are the parts that have changes already.
pub(crate) fn rename_references(
    package: &Package<'_>,
    names: &Names,
    changed: &mut Vec<(String, Vec<u8>)>,
) -> Result<()> {
    if names.sheets.is_empty() {
        return Ok(());
    }
    let places = (0..).zip(&*changed);
    let places: HashMap<String, usize> = places
        .map(|(place, (part, _))| (part.clone(), place))
        .collect();
    for name in package.parts() {
        let content_type = package.content_type(name);
        if !can_refer(name, content_type) {
            continue;
        }
        let known = places.get(name).copied();
        // Those from older programs are not always XML.
        let is_xml = !name.ends_with(".vml");
        let part = match known {
            Some(known) => Part::from_bytes(name, &changed[known].1),
            None => package.read(name),
        };
        let part = match part {
            Ok(part) => part,
            Err(_) if !is_xml => continue,
            Err(error) => return Err(error),
        };
        let mut edits = Edits::new(&part.text);
        if let Err(error) = rename_in(&part.text, names, &mut edits) {
            match is_xml {
                true => return Err(malformed(name, &part.text, error)),
                false => continue,
            }
        }
        if let Some((name, content)) = edited(name, part, edits)? {
            match known {
                Some(known) => changed[known].1 = content,
                None => changed.push((name, content)),
            }
        }
    }
    Ok(())
}

fn rename_in(text: &str, names: &Names, edits: &mut Edits) -> std::result::Result<(), XmlError> {
    let tokens = &Tokens::new(text, &mut Symbols::default())?;
    let is_start = |&token: &usize| tokens.kind(token) == Kind::Start;
    for start in (0..tokens.len()).filter(is_start) {
        let local = tokens.local(start);
        if ATTRIBUTES.iter().any(|(element, ..)| *element == local) {
            rename_attributes(tokens, start, names, edits)?;
        } else if let Some(reference) = reference_in(tokens, start) {
            let end = tokens.partner(start);
            if start + 1 == end {
                continue;
            }
            let old = characters_in(tokens, start)?;
            if let Some(new) = names.rename_reference(&old, reference)
                && edits.repeat(new.len().saturating_sub(old.len()))
            {
                let content = tokens.bytes(&(start + 1..end));
                edits.replace(text, content, false, |output| {
                    output.push_str(&escape_text(&new));
                });
            }
        }
    }
    Ok(())
}

/// Changes the names of sheets in the attributes of an element.
fn rename_attributes(
    tokens: &Tokens<'_>,
    start: usize,
    names: &Names,
    edits: &mut Edits,
) -> std::result::Result<(), XmlError> {
    let local = tokens.local(start);
    let mut found = Vec::new();
    for attribute in tokens.attributes(start) {
        let attribute = attribute?;
        if attribute.namespace != Namespace::NONE {
            if attribute.local == "id" && can_be_about_another(local) {
                return Ok(());
            }
            continue;
        }
        let is_this = |(element, name, _): &&(&str, &str, Reference)| {
            *element == local && *name == attribute.local
        };
        let Some((.., reference)) = ATTRIBUTES.iter().find(is_this) else {
            continue;
        };
        if let Some(new) = names.rename_reference(&attribute.value, *reference) {
            found.push((attribute.span, attribute.value.len(), new));
        }
    }
    for (span, old, new) in found {
        if edits.repeat(new.len().saturating_sub(old)) {
            edits.replace(tokens.text(), span, false, |output| {
                output.push_str(&escape_attribute(&new));
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excel_allows_some_names() {
        for name in ["Sheet 1", "Żółć & <co>", "It's", "a.b!c", &"x".repeat(31)] {
            assert!(can_be_name(name), "{name}");
        }
        for name in [
            "",
            " ",
            "a/b",
            "[1]",
            "a:b",
            "'a",
            "a'",
            "HISTORY",
            "a\nb",
            &"x".repeat(32),
        ] {
            assert!(!can_be_name(name), "{name}");
        }
        assert_eq!(shortened("😀😀a", 4), "😀😀");
        assert_eq!(shortened("a😀😀", 4), "a😀");
    }
}
