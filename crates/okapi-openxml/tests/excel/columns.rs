//! Columns whose texts are translated into other columns.

use okapi_core::{IssueKind, Params, TextFragment, TranslatedUnit, Translations};
use okapi_openxml::{ExcelConfig, ExcelFilter, Package, PartEvent};

use super::merge::workbook_with_table;
use super::options::{cell, filter, merge, sheets, units, workbook_with_styles};
use super::{HIDDEN, STRINGS, data, row, workbook, workbook_with_more};

const SHEET: &str = "xl/sheet1.xml";
const JOINED: &str = "extractExcelSourceAndTargetColumnsJoined.b=true";
const KEEP: &str = "preserveExcelStylesInTargetColumns.b=true";
const BY_SOURCE: &str = "treatExcelSourceColumnStylesForExclusion.b=true";
const ONLY: &str = "extractExcelCellsExplicitlySpecified.b=true";

/// A filter with these pairs of columns and options.
fn pairs(sources: &str, targets: &str, options: &[&str]) -> ExcelFilter {
    let pairs = [("sourceColumns", sources), ("targetColumns", targets)];
    let sheets = sheets(&[(".*", &pairs)]);
    filter(&[&[&*sheets], options].concat())
}

/// A merge without any translations.
fn merge_nothing(filter: &ExcelFilter, file: &[u8]) -> Vec<u8> {
    let package = Package::new(file).unwrap();
    let merged = filter.merge(&package, &Translations::default());
    merged.unwrap().0
}

fn part(file: &[u8], name: &str) -> String {
    Package::new(file).unwrap().read(name).unwrap().text
}

/// The names of the units with their texts and what the document has as their translations.
fn joined_units(filter: &ExcelFilter, file: &[u8]) -> Vec<String> {
    let mut units = Vec::new();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let target = unit.target.map(|target| format!(" = {}", target.text));
            let name = unit.name.unwrap();
            units.push(format!(
                "{name}: {}{}",
                unit.source.text,
                target.unwrap_or_default()
            ));
        }
    };
    let package = Package::new(file).unwrap();
    filter.extract(&package, &mut sink).unwrap();
    units
}

#[test]
fn texts_go_into_the_target_columns() {
    let sheet = data(&[
        row(1, r#" spans="1:3""#, &[("A", 0), ("C", 2)]),
        row(2, "", &[("A", 0), ("B", 2), ("C", 1)]),
        row(3, "", &[("B", 1)]),
        row(4, HIDDEN, &[("A", 1)]),
    ]);
    let sheet = format!(r#"<dimension ref="A1:C4"/>{sheet}"#);
    let file = workbook(Some(STRINGS), &[("s", "", &sheet)]);
    let filter = pairs("A,C", "B,E", &[]);
    let expected = ["s!B1: zero", "s!E1: two", "s!B2: zero", "s!E2: one"];
    assert_eq!(units(&filter, &file), expected);

    let merged = merge(&filter, &file, &["zero", "dwa", "nic", "one"]);
    assert_eq!(merged.issues, []);
    let rows = [
        row(
            1,
            r#" spans="1:5""#,
            &[("A", 0), ("B", 0), ("C", 2), ("E", 4)],
        ),
        row(2, "", &[("A", 0), ("B", 3), ("C", 1), ("E", 1)]),
        // There is nothing to translate into the last column.
        row(3, "", &[]),
        row(4, HIDDEN, &[("A", 1)]),
    ];
    let expected = format!(r#"<dimension ref="A1:E4"/>{}"#, data(&rows));
    assert_eq!(merged.content(SHEET), expected);
    let strings = merged.content("xl/sharedStrings.xml");
    assert!(
        strings.ends_with("<si><t>nic</t></si><si><t>dwa</t></si>"),
        "{strings}"
    );
    // The texts of the source go there even without translations.
    let sheet = part(&merge_nothing(&filter, &file), SHEET);
    assert!(sheet.contains(r#"<c r="E1" t="s"><v>2</v></c>"#), "{sheet}");
}

#[test]
fn pairs_can_come_from_several_options() {
    let sheet = data(&[row(1, "", &[("A", 0), ("B", 1), ("C", 2)])]);
    let file = workbook(Some(STRINGS), &[("a1", "", &sheet), ("b1", "", &sheet)]);
    let options = sheets(&[
        ("a.*", &[("sourceColumns", "A")]),
        (".*", &[("targetColumns", "B,C")]),
    ]);
    let read = |only: &str| units(&filter(&[&options, only]), &file);
    let of_b = ["b1!A1: zero", "b1!B1: one", "b1!C1: two"];
    let expected = [&["a1!B1: zero", "a1!C1: two"][..], &of_b].concat();
    assert_eq!(read(""), expected);
    // Without a source, a column is no target.
    assert_eq!(read(ONLY), ["a1!B1: zero"]);
    // A target can only have one source. Nothing is translated in a source column.
    assert_eq!(
        units(&pairs("A,C,C", "B,B,C", &[ONLY]), &file),
        ["a1!B1: zero", "b1!B1: zero"]
    );
}

#[test]
fn formats_can_be_those_of_either_column() {
    let cells = [
        cell("A1", "s", 0, "0"),
        cell("B1", "s", 1, "2"),
        cell("C1", "s", 1, "2"),
        cell("D1", "s", 0, "0"),
    ];
    let sheet = format!(
        r#"<sheetData><row r="1">{}</row></sheetData>"#,
        cells.concat()
    );
    // The second format has a red text.
    let formats = [[0, 0, 0, 0], [0, 1, 0, 0]];
    let file = workbook_with_styles(STRINGS, &sheet, &formats, "");
    let red = "tsExcelExcludedColors.i=1\nccc0=FF0000";
    for (options, texts, formats) in [
        // B1 is red, and so are C1 and its copy.
        (&[red][..], &[][..], ["1", "1"]),
        (&[red, BY_SOURCE], &[], ["1", "1"]),
        (&[red, KEEP], &["s!D1: two"], ["1", "0"]),
        (&[red, KEEP, BY_SOURCE], &["s!B1: zero"], ["1", "0"]),
        (&[KEEP], &["s!B1: zero", "s!D1: two"], ["1", "0"]),
    ] {
        let filter = pairs("A,C", "B,D", options);
        assert_eq!(units(&filter, &file), texts, "{options:?}");
        let targets = vec!["x"; texts.len()];
        let merged = merge(&filter, &file, &targets).content(SHEET);
        for (column, format) in ["B1", "D1"].iter().zip(formats) {
            let cell = format!(r#"<c r="{column}" s="{format}""#);
            assert!(merged.contains(&cell), "{options:?} {merged}");
        }
    }
}

#[test]
fn other_values_and_formulas_go_there_too() {
    let row = |number: u32, target: &str| {
        let formula = match number {
            1 => r#"<f t="shared" ref="A1:A2" si="0">C1*2</f>"#,
            2 => r#"<f t="shared" si="0"/>"#,
            _ => "<f>C3*2</f>",
        };
        let source = format!(r#"<c r="A{number}">{formula}<v>2</v></c>"#);
        format!(r#"<row r="{number}">{source}{target}</row>"#)
    };
    // The formula of the second cell depends on that of the first one.
    let own = [
        r#"<c r="B1"><f t="shared" ref="B1:B4" si="1">D1</f><v>5</v></c>"#,
        "",
        "",
    ];
    let last = r#"<c r="B4"><f t="shared" si="1"/><v>5</v></c>"#;
    let sheet = |targets: [&str; 3], last: &str| {
        let rows = (1..)
            .zip(targets)
            .map(|(number, target)| row(number, target));
        let rows = rows.collect::<String>();
        format!(r#"<sheetData>{rows}<row r="4">{last}</row></sheetData>"#)
    };
    let before = sheet(own, last);
    let chain = "<calcChain><c r=\"B1\" i=\"1\"/></calcChain>";
    let file = workbook_with_more(
        None,
        &[("s", "", &before)],
        &[("xl/calcChain.xml", "x/calcChain+xml", chain)],
        &[],
        &[("calcChain", "calcChain.xml")],
    );
    // The last cell has no source, but it is not left out if the formats stay.
    let filter = pairs("A", "B", &[KEEP]);
    assert_eq!(units(&filter, &file), [""; 0]);
    let merged = merge_nothing(&filter, &file);
    let targets = [
        r#"<c r="B1"><f>A1</f><v>2</v></c>"#,
        r#"<c r="B2"><f>A2</f><v>2</v></c>"#,
        r#"<c r="B3"><f>C3*2</f><v>2</v></c>"#,
    ];
    let expected = sheet(targets, r#"<c r="B4"><f>D4</f><v>5</v></c>"#);
    let text = part(&merged, SHEET);
    assert!(text.contains(&expected), "{text}");
    // Excel makes a new list of formulas.
    let relationships = part(&merged, "xl/_rels/workbook.xml.rels");
    assert!(!relationships.contains("calcChain"), "{relationships}");
    assert!(relationships.contains("/worksheet"), "{relationships}");
}

#[test]
fn cells_that_share_a_formula_keep_it() {
    let formula = |cell: &str, formula: &str| format!(r#"<c r="{cell}">{formula}<v>1</v></c>"#);
    let first = r#"<f t="shared" ref="B1:C4" si="7">IF($A1&lt;D$1,"A1",Sheet!A1)</f>"#;
    let other = r#"<f t="shared" si="7"/>"#;
    let source = |row: u32| format!(r#"<c r="A{row}"><v>{row}</v></c>"#);
    let row = |number: u32, attributes: &str, cells: [String; 2]| {
        let source = source(number);
        let cells = cells.concat();
        format!(r#"<row r="{number}"{attributes}>{source}{cells}</row>"#)
    };
    let sheet = [
        row(1, "", [formula("B1", first), formula("C1", other)]),
        row(2, "", [formula("B2", other), formula("C2", other)]),
        row(3, HIDDEN, [formula("B3", other), formula("C3", other)]),
    ];
    let sheet = format!("<sheetData>{}</sheetData>", sheet.concat());
    let file = workbook(None, &[("s", "", &sheet)]);
    let merged = part(&merge_nothing(&pairs("A", "B", &[]), &file), SHEET);
    let new = |cell: &str, own: &str| formula(cell, &format!("<f>{own}</f>"));
    let value = |cell: &str, value: u32| format!(r#"<c r="{cell}"><v>{value}</v></c>"#);
    let expected = [
        row(
            1,
            "",
            [value("B1", 1), new("C1", r#"IF($A1&lt;E$1,"A1",Sheet!B1)"#)],
        ),
        row(
            2,
            "",
            [value("B2", 2), new("C2", r#"IF($A2&lt;E$1,"A1",Sheet!B2)"#)],
        ),
        row(
            3,
            HIDDEN,
            [
                new("B3", r#"IF($A3&lt;D$1,"A1",Sheet!A3)"#),
                new("C3", r#"IF($A3&lt;E$1,"A1",Sheet!B3)"#),
            ],
        ),
    ];
    let expected = format!("<sheetData>{}</sheetData>", expected.concat());
    assert!(merged.contains(&expected), "{merged}");
}

#[test]
fn no_cell_is_computed_from_itself() {
    let sources = [
        "<f>B1*2</f>",
        r#"<f t="shared" ref="A2:A3" si="0">SUM(B2:C2)</f>"#,
        r#"<f t="shared" si="0"/>"#,
    ];
    let row = |(number, source): (usize, &str)| {
        let cells = format!(r#"<c r="A{number}">{source}<v>4</v></c><c r="B{number}"#);
        [&format!(r#"<row r="{number}">{cells}"#), r#""><v>"#].concat()
    };
    let sheet = |value: &str| {
        let rows = (1..).zip(sources).map(row);
        let rows = rows.map(|row| format!("{row}{value}</v></c></row>"));
        format!("<sheetData>{}</sheetData>", rows.collect::<String>())
    };
    let file = workbook(None, &[("s", "", &sheet("2"))]);
    let merged = part(&merge_nothing(&pairs("A", "B", &[]), &file), SHEET);
    assert!(merged.contains(&sheet("4")), "{merged}");

    // A text that is left without its formula is still no text to translate.
    let sheet = |target: &str| {
        let source = r#"<c r="A1" t="str"><f>s!B1&amp;"x"</f><v>zerox</v></c>"#;
        let target = format!(r#"<c r="B1"{target}</c>"#);
        format!(r#"<sheetData><row r="1">{source}{target}</row></sheetData>"#)
    };
    let before = sheet(r#" t="s"><v>0</v>"#);
    let file = workbook(Some(STRINGS), &[("s", "", &before)]);
    let filter = pairs("A", "B", &[]);
    assert_eq!(units(&filter, &file), [""; 0]);
    let merged = part(&merge_nothing(&filter, &file), SHEET);
    let expected = sheet(r#" t="str"><v>zerox</v>"#);
    assert!(merged.contains(&expected), "{merged}");
}

#[test]
fn a_column_twice_counts_once() {
    let sheet = data(&[
        row(1, "", &[("A", 0), ("B", 1), ("C", 2)]),
        row(2, "", &[("A", 0)]),
    ]);
    let file = workbook(Some(STRINGS), &[("s", "", &sheet)]);
    // There is no second source for the second target.
    let filter = pairs("A,A", "B,C", &[]);
    assert_eq!(
        units(&filter, &file),
        ["s!B1: zero", "s!C1: two", "s!B2: zero"]
    );
    // Both come before the next one.
    let filter = pairs("A,C", "B,B,D", &[]);
    assert_eq!(
        units(&filter, &file),
        ["s!B1: zero", "s!D1: two", "s!B2: zero"]
    );
    // Each source has what it had before, and in the second row that is nothing.
    let filter = pairs("A,B", "B,C", &[]);
    assert_eq!(units(&filter, &file), ["s!C1: one"]);
}

#[test]
fn headers_in_target_columns_name_their_columns() {
    let file = workbook_with_table(["Price", "Unit", "Total"], ["Sales[Unit]", "", ""]);
    let filter = pairs("A", "B", &[]);
    assert_eq!(units(&filter, &file), ["s!B1: Price", "s!B3: Total"]);
    let merged = merge(&filter, &file, &["Cena", "Total"]);
    let table = merged.part("xl/table1.xml");
    assert!(table.contains(r#"name="Price""#), "{table}");
    assert!(table.contains(r#"name="Cena""#), "{table}");
    let sheet = merged.part(SHEET);
    assert!(sheet.contains("Sales[Cena]"), "{sheet}");

    // Two columns cannot have the same name.
    let merged = merge_nothing(&filter, &file);
    let table = part(&merged, "xl/table1.xml");
    assert!(table.contains(r#"name="Price2""#), "{table}");
    let texts = units(&ExcelFilter::new(), &merged);
    assert_eq!(texts[..2], ["s!A1: Price", "s!B1: Price2"]);
}

#[test]
fn a_joined_text_is_the_translation_so_far() {
    let rows = [
        row(1, "", &[("A", 0), ("B", 2)]),
        row(2, "", &[("A", 2)]),
        // This has formatting in both columns.
        row(3, "", &[("A", 1), ("B", 3)]),
        row(4, "", &[("B", 2)]),
        r#"<row r="5"><c r="A5"><v>5</v></c><c r="B5" t="s"><v>0</v></c></row>"#.to_owned(),
        r#"<row r="6"><c r="A6" t="s"><v>0</v></c><c r="B6"><v>7</v></c></row>"#.to_owned(),
    ];
    let more = "<si><r><rPr><i/></rPr><t>je</t></r><r><t>den</t></r></si>";
    let sheet = data(&rows);
    let file = workbook(Some(&format!("{STRINGS}{more}")), &[("s", "", &sheet)]);
    let filter = pairs("A", "B", &[JOINED]);
    let found = joined_units(&filter, &file);
    // A number has no translation, so the text next to it is one to translate.
    let expected = [
        "s!B1: zero = two",
        "s!B2: two",
        "s!B3: one = jeden",
        "s!B5: zero",
    ];
    assert_eq!(found, expected);

    // What is there stays without a translation, and an empty cell gets the source.
    let merged = part(&merge_nothing(&filter, &file), SHEET);
    let copy = r#"<c r="B2" t="inlineStr"><is><t xml:space="preserve">two</t></is></c>"#;
    let expected = |copy: &str| {
        let row = format!(r#"<c r="A2" t="s"><v>2</v></c>{copy}</row>"#);
        sheet.replace(r#"<c r="A2" t="s"><v>2</v></c></row>"#, &row)
    };
    assert!(merged.contains(&expected(copy)), "{merged}");

    // Each translation is for the target column, whose codes are after those of the source.
    let package = Package::new(&file).unwrap();
    let mut translations = Translations::default();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let source = unit.source.into_owned();
            let so_far = unit.target.map(TextFragment::into_owned);
            let mut target = so_far.unwrap_or_else(|| source.clone());
            target.text = target.text.replace("two", "2").replace("je", "JE").into();
            let target = Some(target);
            let translated = TranslatedUnit { source, target };
            translations.units.insert(unit.id.to_string(), translated);
        }
    };
    filter.extract(&package, &mut sink).unwrap();
    let (merged, report) = filter.merge(&package, &translations).unwrap();
    assert_eq!(report.issues, []);
    let strings = part(&merged, "xl/sharedStrings.xml");
    let changed = more.replace("je", "JE");
    assert!(
        strings.contains(&format!("{changed}<si><t>2</t></si>")) || strings.contains(&changed),
        "{strings}"
    );
    let found = joined_units(&filter, &merged);
    assert_eq!(found[..2], ["s!B1: zero = 2", "s!B2: two = 2"]);

    // A code of the source has no place in the target column.
    let mut wrong = translations.clone();
    for unit in wrong.units.values_mut() {
        if !unit.source.codes.is_empty() {
            unit.target = Some(unit.source.clone());
        }
    }
    let (_, report) = filter.merge(&package, &wrong).unwrap();
    let unknown = |kind: &IssueKind| matches!(kind, IssueKind::UnknownCode(_));
    assert!(
        report.issues.iter().any(|issue| unknown(&issue.kind)),
        "{report:?}"
    );
}

/// Like in Okapi, what a rule finds in the source takes no number from the translation.
#[test]
fn rules_do_not_change_the_numbers_of_a_translation() {
    let bold = "<rPr><b/></rPr>";
    let strings = [
        "<si><t>Hello {0}</t></si>".to_owned(),
        format!("<si><r>{bold}<t>Hello</t></r><r><t> {{0}}</t></r></si>"),
        format!("<si><r><t>{{</t></r><r>{bold}<t>0</t></r><r><t>}} hi</t></r></si>"),
        format!("<si><r>{bold}<t>so far</t></r><r><t> {{0}}</t></r></si>"),
    ];
    let rows = [0, 1, 2].map(|number| row(number + 1, "", &[("A", number), ("B", 3)]));
    let file = workbook(Some(&strings.concat()), &[("s", "", &data(&rows))]);
    let rules = [
        JOINED,
        "useCodeFinder.b=true",
        "codeFinderRules.count.i=1",
        r"codeFinderRules.rule0=\{[^}]*\}",
    ];
    let filter = pairs("A", "B", &rules);
    let package = Package::new(&file).unwrap();
    let mut translations = Translations::default();
    let mut numbers = Vec::new();
    filter
        .extract(&package, &mut |event: PartEvent<'_>| {
            let PartEvent::TextUnit(unit) = event else {
                return;
            };
            let source = unit.source.into_owned();
            let mut target = unit.target.unwrap().into_owned();
            let ids = |text: &TextFragment<'_>| -> Vec<u32> {
                text.codes.iter().map(|code| code.id).collect()
            };
            numbers.push((ids(&source), ids(&target)));
            target.text = target.text.replace("so far", "better").into();
            let target = Some(target);
            let translated = TranslatedUnit { source, target };
            translations.units.insert(unit.id.to_string(), translated);
        })
        .unwrap();
    let expected = [
        (vec![1], vec![1, 1, 2]),
        (vec![1, 1, 2], vec![2, 2, 3]),
        (vec![2], vec![2, 2, 3]),
    ];
    assert_eq!(numbers, expected);
    let (merged, report) = filter.merge(&package, &translations).unwrap();
    assert_eq!(report.issues, []);
    let new = strings[3].replace("so far", "better");
    let new = new.replace("<t> ", r#"<t xml:space="preserve"> "#);
    let merged = part(&merged, "xl/sharedStrings.xml");
    assert!(merged.contains(&new), "{merged}");

    // The problems have the numbers of the XLIFF.
    for unit in translations.units.values_mut() {
        for code in &mut unit.target.as_mut().unwrap().codes {
            code.id += u32::from(code.id == 3) * 6;
        }
    }
    let (_, report) = filter.merge(&package, &translations).unwrap();
    let kinds: Vec<_> = report.issues.into_iter().map(|issue| issue.kind).collect();
    let of_unit = [
        IssueKind::UnknownCode("9".to_owned()),
        IssueKind::MissingCode("3".to_owned()),
    ];
    assert_eq!(kinds, [of_unit.clone(), of_unit].concat());
}

#[test]
fn a_translation_can_have_no_codes_but_those_of_rules() {
    let bold = "<rPr><b/></rPr>";
    let strings = [
        format!("<si><r>{bold}<t>Hello</t></r><r><t> world</t></r></si>"),
        format!("<si><r>{bold}<t>so {{0}} far</t></r></si>"),
        format!("<si><r>{bold}<t>{{1}}</t></r></si>"),
    ];
    let rows = [(0, 1), (0, 2), (2, 1)];
    let rows = (1..).zip(rows);
    let rows =
        rows.map(|(number, (source, target))| row(number, "", &[("A", source), ("B", target)]));
    let sheet = data(&rows.collect::<Vec<_>>());
    let file = workbook(Some(&strings.concat()), &[("s", "", &sheet)]);
    let rules = [
        JOINED,
        "useCodeFinder.b=true",
        "codeFinderRules.count.i=1",
        r"codeFinderRules.rule0=\{[^}]*\}",
    ];
    let filter = pairs("A", "B", &rules);
    let package = Package::new(&file).unwrap();
    let mut translations = Translations::default();
    let mut found = Vec::new();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let source = unit.source.into_owned();
            let mut target = unit.target.unwrap().into_owned();
            let show = |text: &TextFragment<'_>| {
                let codes = text
                    .codes
                    .iter()
                    .map(|code| format!("{}{}", code.id, code.data));
                format!("{}|{}", text.text, codes.collect::<Vec<_>>().join(","))
            };
            found.push(format!("{} = {}", show(&source), show(&target)));
            target.text.to_mut().push('!');
            let target = Some(target);
            let translated = TranslatedUnit { source, target };
            translations.units.insert(unit.id.to_string(), translated);
        }
    };
    filter.extract(&package, &mut sink).unwrap();
    let expected = [
        "Hello world|1<run1>,1</run1> = so  far|1{0}",
        "Hello world|1<run1>,1</run1> = |1{1}",
        "|1{1} = so  far|1{0}",
    ];
    assert_eq!(found, expected);
    let (merged, report) = filter.merge(&package, &translations).unwrap();
    assert_eq!(report.issues, []);
    let merged = part(&merged, "xl/sharedStrings.xml");
    for new in ["so {0} far!", "{1}!"] {
        let new = format!("<si><r>{bold}<t>{new}</t></r></si>");
        assert!(merged.contains(&new), "{merged}");
    }
}

/// Like in Okapi, the unit then has the code for what is hidden.
#[test]
fn hidden_text_in_joined_columns_is_a_code() {
    let strings = concat!(
        r#"<si><r><rPr><color rgb="FFFF0000"/></rPr><t>hidden</t></r></si>"#,
        "<si><r><rPr><b/></rPr><t>so</t></r><r><t> far</t></r></si>",
    );
    let sheet = data(&[
        row(1, "", &[("A", 0), ("B", 1)]),
        row(2, "", &[("A", 1), ("B", 0)]),
    ]);
    let file = workbook(Some(strings), &[("s", "", &sheet)]);
    let options = [
        JOINED,
        "bPreferenceTranslateWordExcludeColors.b=true",
        "tsWordExcludedColors.i=1",
        "yyy0=FF0000",
    ];
    let filter = pairs("A", "B", &options);
    let package = Package::new(&file).unwrap();
    let mut found = Vec::new();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let show = |text: &TextFragment<'_>| {
                let codes = text.codes.iter().map(|code| &*code.data);
                format!("{}|{}", text.text, codes.collect::<String>())
            };
            found.push(format!(
                "{} = {}",
                show(&unit.source),
                show(&unit.target.unwrap())
            ));
        }
    };
    filter.extract(&package, &mut sink).unwrap();
    let expected = [
        "|<run1/> = so far|<run2></run2>",
        "so far|<run1></run1> = |<run2/>",
    ];
    assert_eq!(found, expected);
}

/// The formula is too long, so the cell that shares it only keeps its result.
#[test]
fn results_without_their_formula_are_no_texts() {
    let formula = "1+".repeat(5000);
    let sheet = |target: &str, other: &str| {
        let source = r#"<c r="A1" t="s"><v>0</v></c>"#;
        let other = format!(r#"<c r="C1" t="str">{other}<v>result</v></c>"#);
        let last = r#"<c r="D1" t="s"><v>1</v></c>"#;
        format!(r#"<sheetData><row r="1">{source}{target}{other}{last}</row></sheetData>"#)
    };
    let shared = format!(r#"<f t="shared" ref="B1:C1" si="0">{formula}1</f>"#);
    let target = format!(r#"<c r="B1" t="str">{shared}<v>result</v></c>"#);
    let before = sheet(&target, r#"<f t="shared" si="0"/>"#);
    let file = workbook(Some(STRINGS), &[("s", "", &before)]);
    let filter = pairs("A", "B", &[]);
    assert_eq!(units(&filter, &file), ["s!B1: zero", "s!D1: one"]);
    let merged = part(&merge_nothing(&filter, &file), SHEET);
    let expected = sheet(r#"<c r="B1" t="s"><v>0</v></c>"#, "");
    assert!(merged.contains(&expected), "{merged}");
    // A text that takes the place of the other one has a unit.
    let filter = pairs("A,D", "B,C", &[]);
    assert_eq!(units(&filter, &file), ["s!B1: zero", "s!C1: one"]);
}

#[test]
fn joined_columns_need_units_of_their_own() {
    let sheet = data(&[row(1, "", &[("A", 0), ("B", 2)]), row(2, "", &[("A", 1)])]);
    let file = workbook(Some(STRINGS), &[("s", "", &sheet)]);
    let filter = pairs("A", "B", &[JOINED, "translateExcelCellsCopied.b=false"]);
    assert_eq!(units(&filter, &file), ["s!B1: two"]);
    assert!(merge_nothing(&filter, &file) == file);
}

#[test]
fn the_pairs_are_read_from_the_file_with_the_options() {
    let params = Params::parse(&format!("#v1\n{JOINED}\n{KEEP}\n{BY_SOURCE}\n{ONLY}\n"));
    let config = ExcelConfig::from_params(&params).unwrap();
    assert!(config.join_columns && config.keep_target_formats);
    assert!(config.use_source_formats && config.only_target_columns);
    let default = ExcelConfig::default();
    assert!(!default.join_columns && !default.keep_target_formats);
    assert!(!default.use_source_formats && !default.only_target_columns);
}
