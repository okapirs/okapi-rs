//! The texts of Excel documents. The whole of a document is checked against Tikal in
//! `okapi-cli`.

use okapi_openxml::{ExcelFilter, Package, PackageError, PartEvent};

mod common;

const NAMESPACES: &str = concat!(
    r#" xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main""#,
    r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
    r#" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#,
);
const EXCEL: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
const WORKBOOK: &str = "xl/workbook.xml";
const CHART: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// A worksheet: its name, more attributes in the workbook, and what is in its XML. A sheet
/// with a chart alone starts with `<chartsheet`.
type Sheet<'a> = (&'a str, &'a str, &'a str);

/// A workbook with the strings that its worksheets share, if there are any.
fn workbook(strings: Option<&str>, sheets: &[Sheet<'_>]) -> Vec<u8> {
    workbook_with(strings, sheets, &[], &[])
}

/// A workbook with more parts, their paths, content types and XML, and more relationships, the
/// parts that they are of, their types and targets. The XML for the workbook itself is what
/// comes after its sheets.
fn workbook_with(
    strings: Option<&str>,
    sheets: &[Sheet<'_>],
    parts: &[(&str, &str, &str)],
    relationships: &[(&str, &str, &str)],
) -> Vec<u8> {
    // The styles and the theme are found through the workbook.
    let of_workbook = |kind| {
        let path = format!("xl/{kind}.xml");
        let is_there = parts.iter().any(|(part, ..)| *part == path);
        is_there.then(|| (kind, format!("{kind}.xml")))
    };
    let of_workbook: Vec<_> = ["styles", "theme"]
        .into_iter()
        .filter_map(of_workbook)
        .collect();
    let of_workbook: Vec<_> = of_workbook
        .iter()
        .map(|(kind, path)| (*kind, &**path))
        .collect();
    workbook_with_more(strings, sheets, parts, relationships, &of_workbook)
}

/// The same with more relationships of the workbook, their types and targets.
fn workbook_with_more(
    strings: Option<&str>,
    sheets: &[Sheet<'_>],
    parts: &[(&str, &str, &str)],
    relationships: &[(&str, &str, &str)],
    more: &[(&str, &str)],
) -> Vec<u8> {
    let mut files = Vec::new();
    let mut types =
        format!(r#"<Override PartName="/xl/workbook.xml" ContentType="{EXCEL}.sheet.main+xml"/>"#);
    let mut add = |path: &str, content_type: &str, xml: String| {
        types += &format!(r#"<Override PartName="/{path}" ContentType="{content_type}"/>"#);
        files.push((path.to_owned(), xml));
    };
    let mut list = String::new();
    let mut of_workbook = vec![("sharedStrings".to_owned(), "sharedStrings.xml".to_owned())];
    for (number, (name, attributes, xml)) in (1..).zip(sheets) {
        list +=
            &format!(r#"<sheet name="{name}" sheetId="{number}" r:id="r{number}"{attributes}/>"#);
        of_workbook.push(("worksheet".to_owned(), format!("sheet{number}.xml")));
        let (kind, xml) = match xml.starts_with("<chartsheet") {
            true => ("chartsheet", (*xml).to_owned()),
            false => {
                let xml = format!("<worksheet{NAMESPACES}>{xml}</worksheet>");
                ("worksheet", xml)
            }
        };
        let path = format!("xl/sheet{number}.xml");
        add(&path, &format!("{EXCEL}.{kind}+xml"), xml);
    }
    let more = more
        .iter()
        .map(|(kind, target)| ((*kind).to_owned(), (*target).to_owned()));
    of_workbook.extend(more);
    if let Some(strings) = strings {
        let xml = format!("<sst{NAMESPACES}>{strings}</sst>");
        add(
            "xl/sharedStrings.xml",
            &format!("{EXCEL}.sharedStrings+xml"),
            xml,
        );
    }
    let mut after_sheets = "";
    for (path, content_type, xml) in parts {
        match *path {
            WORKBOOK => after_sheets = xml,
            _ => add(path, content_type, (*xml).to_owned()),
        }
    }
    let list_of = |relationships: &[(String, String)]| {
        let relationships = relationships
            .iter()
            .enumerate()
            .map(|(number, (kind, target))| {
                format!(
                    r#"<Relationship Id="r{number}" Type="{OFFICE}/{kind}" Target="{target}"/>"#
                )
            });
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#,
            relationships.collect::<String>()
        )
    };
    for (part, kind, target) in relationships {
        let (directory, name) = part.rsplit_once('/').unwrap();
        let relationship = [((*kind).to_owned(), (*target).to_owned())];
        files.push((
            format!("{directory}/_rels/{name}.rels"),
            list_of(&relationship),
        ));
    }
    files.push((
        "xl/_rels/workbook.xml.rels".to_owned(),
        list_of(&of_workbook),
    ));
    let main = [("officeDocument".to_owned(), "xl/workbook.xml".to_owned())];
    files.push(("_rels/.rels".to_owned(), list_of(&main)));
    let xml = format!("<workbook{NAMESPACES}><sheets>{list}</sheets>{after_sheets}</workbook>");
    files.push((WORKBOOK.to_owned(), xml));
    let xml = format!(
        concat!(
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
            r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
            "{}</Types>"
        ),
        types
    );
    files.push(("[Content_Types].xml".to_owned(), xml));
    let files = files.iter().map(|(path, xml)| (&**path, &**xml));
    common::zip(&files.collect::<Vec<_>>(), common::Style::default())
}

/// The names of the units, or their identifiers, and their texts.
fn units(file: &[u8]) -> Result<Vec<String>, PackageError> {
    let mut units = Vec::new();
    ExcelFilter::new().extract(&Package::new(file)?, &mut |event| {
        if let PartEvent::TextUnit(unit) = event {
            let name = unit.name.unwrap_or_else(|| unit.id.to_string().into());
            units.push(format!("{name}: {}", unit.source.text));
        }
    })?;
    Ok(units)
}

fn row(row: u32, hidden: &str, cells: &[(&str, u32)]) -> String {
    let cells = cells
        .iter()
        .map(|(column, string)| format!(r#"<c r="{column}{row}" t="s"><v>{string}</v></c>"#));
    format!(
        r#"<row r="{row}"{hidden}>{}</row>"#,
        cells.collect::<String>()
    )
}

fn data(rows: &[String]) -> String {
    format!("<sheetData>{}</sheetData>", rows.concat())
}

const HIDDEN: &str = r#" hidden="1""#;
const HIDDEN_SHEET: &str = r#" state="hidden""#;
const STRINGS: &str = concat!(
    "<si><t>zero</t></si>",
    r#"<si><r><t>on</t></r><r><rPr><b/></rPr><t>e</t></r><rPh sb="0" eb="1"><t>uno</t></rPh></si>"#,
    "<si><t>two</t></si>",
);

#[test]
fn texts_are_in_the_order_of_the_cells() {
    let first = data(&[row(1, "", &[("B", 2), ("A", 1)]), row(3, "", &[("A", 2)])]);
    let second = concat!(
        r#"<sheetData><row><c t="inlineStr"><is><t>own</t></is></c><c t="str"><v>value</v></c>"#,
        r#"<c t="str"><f>A1</f><v>result</v></c><c><v>7</v></c></row></sheetData>"#
    );
    let file = workbook(
        Some(STRINGS),
        &[("One", "", &first), ("R&amp;D", "", second)],
    );
    let expected = [
        "One!A1: one",
        "One!B1: two",
        "One!A3: two",
        "R&D!A1: own",
        "R&D!B1: value",
    ];
    assert_eq!(units(&file).unwrap(), expected);
    // There does not have to be a part with strings.
    let file = workbook(None, &[("R&amp;D", "", second)]);
    assert_eq!(units(&file).unwrap(), &expected[3..]);
}

#[test]
fn groups_are_worksheets_and_rows() {
    let first = data(&[
        row(1, HIDDEN, &[("A", 0)]),
        r#"<row r="2"><c r="A2" t="s"/></row>"#.to_owned(),
        r#"<row r="3"><c r="A3"><v>1</v></c></row>"#.to_owned(),
        row(4, "", &[("A", 0)]),
    ]);
    let second = r#"<sheetData><row><c t="s"/></row></sheetData>"#;
    let third = data(&[row(1, "", &[("A", 0)])]);
    let file = workbook(
        Some(STRINGS),
        &[("a", "", &first), ("b", "", second), ("c", "", &third)],
    );
    let mut events = Vec::new();
    let filter = ExcelFilter::new();
    let package = Package::new(&file).unwrap();
    let result = filter.extract(&package, &mut |event| {
        events.push(match event {
            PartEvent::StartPart(path) => path.to_owned(),
            PartEvent::TextUnit(unit) => unit.name.unwrap().into_owned(),
            PartEvent::StartGroup(group) => {
                let id = group.id.to_string();
                let (_, number) = id.split_once('-').unwrap();
                format!("{number} {}", group.name.unwrap())
            }
            PartEvent::EndGroup => "end".to_owned(),
        });
    });
    result.unwrap();
    // A row or worksheet counts if it has cells for strings, and is there if they have any.
    let expected = [
        "xl/sharedStrings.xml",
        "sg1 a",
        "sg1 1",
        "end",
        "sg3 4",
        "a!A4",
        "end",
        "end",
        "sg3 c",
        "sg1 1",
        "c!A1",
        "end",
        "end",
        "xl/sheet1.xml",
        "xl/sheet2.xml",
        "xl/sheet3.xml",
    ];
    assert_eq!(events, expected);
}

#[test]
fn what_is_hidden_has_no_texts() {
    let columns = r#"<cols><col min="2" max="3" hidden="1"/></cols>"#;
    let rows = [
        row(1, "", &[("A", 0), ("B", 0), ("D", 0)]),
        row(2, HIDDEN, &[("A", 0), ("D", 0)]),
    ];
    let visible = format!(
        r#"{columns}{}<mergeCells><mergeCell ref="D2:D3"/></mergeCells>"#,
        data(&rows)
    );
    let hidden = data(&[row(1, "", &[("A", 2), ("B", 2)]), row(2, "", &[("A", 2)])]);
    let file = |formula: &str| {
        let shows = format!(
            r#"<sheetData><row r="1"><c r="A1" t="str"><f t="array" ref="A1:A2">{formula}</f><v>two</v></c></row></sheetData>"#
        );
        let sheets = [
            ("a", "", &*visible),
            ("b", HIDDEN_SHEET, &hidden),
            ("c", "", &shows),
        ];
        workbook(Some(STRINGS), &sheets)
    };
    let expected = ["a!A1: zero", "a!D1: zero", "a!D2: zero"];
    assert_eq!(units(&file("SUM(b!A1:B1)")).unwrap(), expected);
    // Another worksheet shows part of the hidden one.
    let expected = [&expected[..], &["b!A1: two", "b!A2: two"]].concat();
    assert_eq!(units(&file("b!A1:B2")).unwrap(), expected);
}

#[test]
fn comments_and_charts_have_texts() {
    let comments = format!(
        concat!(
            "<comments{}><commentList>",
            "<comment><text><r><t>with a run</t></r></text></comment>",
            "<comment><text><t>without</t></text></comment>",
            "<comment><text><t/></text></comment>",
            "<comment><text><t>both, </t><r><t>this too</t></r></text></comment>",
            "</commentList></comments>"
        ),
        NAMESPACES
    );
    let chart = format!("<c{NAMESPACES}><a:p><a:r><a:t>title</a:t></a:r></a:p></c>");
    let parts = [
        (
            "xl/comments1.xml",
            &*format!("{EXCEL}.comments+xml"),
            &*comments,
        ),
        ("xl/chart1.xml", CHART, &chart),
        ("xl/drawing1.xml", "application/xml", "<d/>"),
    ];
    let relationships = [
        ("xl/sheet1.xml", "comments", "comments1.xml"),
        ("xl/sheet2.xml", "drawing", "drawing1.xml"),
        ("xl/drawing1.xml", "chart", "chart1.xml"),
    ];
    let texts = |first: &str, second: &str| {
        let sheets = [("a", first, ""), ("b", second, "")];
        let units = units(&workbook_with(None, &sheets, &parts, &relationships)).unwrap();
        let units = units
            .iter()
            .map(|unit| unit.split_once('-').unwrap().1.to_owned());
        units.collect::<Vec<_>>()
    };
    // Okapi leaves out comments without a run, so these are not among the numbers.
    let comments = ["tu1: with a run", "text1: without", "tu2: both, this too"];
    assert_eq!(texts("", ""), [&comments[..], &["tu1: title"]].concat());
    let hidden = r#" state="hidden""#;
    assert_eq!(texts("", hidden), comments);
    assert_eq!(texts(hidden, ""), ["tu1: title"]);
}

#[test]
fn a_string_can_declare_its_own_prefix() {
    let strings = concat!(
        "<si><t>zero</t></si>",
        r#"<si><x:t xmlns:x="http://schemas.openxmlformats.org/spreadsheetml/2006/main">one</x:t></si>"#,
        "<si><t>two</t></si>",
    );
    let sheet = data(&[row(1, "", &[("A", 0), ("B", 1), ("C", 2), ("D", 0)])]);
    let file = workbook(Some(strings), &[("a", "", &sheet)]);
    let expected = ["a!A1: zero", "a!B1: one", "a!C1: two", "a!D1: zero"];
    assert_eq!(units(&file).unwrap(), expected);
}

#[test]
fn long_strings_can_be_in_many_cells() {
    let text = "x".repeat(20_000);
    let strings = format!(
        "<si><t>{text}</t></si><si>{}</si>",
        "<r><t/></r>".repeat(2_000)
    );
    let sheet = data(&[row(1, "", &[("A", 0), ("B", 1), ("C", 0), ("D", 1)])]);
    let file = workbook(Some(&strings), &[("a", "", &sheet)]);
    let expected = [format!("a!A1: {text}"), format!("a!C1: {text}")];
    assert_eq!(units(&file).unwrap(), expected);

    // This would be 2 GB of text.
    let strings = format!("<si><t>{}</t></si>", "x".repeat(2_000_000));
    let rows: Vec<_> = (1..=1_000)
        .map(|number| row(number, "", &[("A", 0)]))
        .collect();
    let file = workbook(Some(&strings), &[("a", "", &data(&rows))]);
    let error = units(&file).unwrap_err().to_string();
    assert!(error.contains("the cells have too much text"), "{error}");
}

#[test]
fn broken_documents_are_errors() {
    let broken = [("a", "", "<sheetData>")];
    let error = units(&workbook(None, &broken)).unwrap_err().to_string();
    assert!(error.contains("xl/sheet1.xml"), "{error}");
    let sheet = data(&[row(1, "", &[("A", 0)])]);
    let sheets = [("a", "", &*sheet)];
    let error = units(&workbook(Some("<si><t></si>"), &sheets)).unwrap_err();
    assert!(
        error.to_string().contains("xl/sharedStrings.xml"),
        "{error}"
    );
    // Excel does not open this, but there is no text to miss.
    assert_eq!(units(&workbook(Some(""), &sheets)).unwrap(), [""; 0]);
}

#[test]
fn charts_of_hidden_sheets_are_left_out() {
    let chart = |text: &str| {
        format!(
            "<c:chart xmlns:c=\"urn:c\"{NAMESPACES}><a:p><a:r><a:t>{text}</a:t></a:r></a:p></c:chart>"
        )
    };
    let charts = [chart("First"), chart("Second")];
    let parts = [
        ("xl/drawing1.xml", "application/xml", "<d/>"),
        ("xl/drawing2.xml", "application/xml", "<d/>"),
        ("xl/chart1.xml", CHART, charts[0].as_str()),
        ("xl/chart2.xml", CHART, charts[1].as_str()),
    ];
    let relationships = [
        ("xl/sheet1.xml", "drawing", "drawing1.xml"),
        ("xl/sheet2.xml", "drawing", "drawing2.xml"),
        ("xl/drawing1.xml", "chart", "chart1.xml"),
        ("xl/drawing2.xml", "chart", "chart2.xml"),
    ];
    let sheets = [
        ("a", HIDDEN_SHEET, "<chartsheet/>"),
        ("b", "", "<chartsheet/>"),
    ];
    let file = workbook_with(None, &sheets, &parts, &relationships);
    let units = units(&file).unwrap();
    assert_eq!(units.len(), 1);
    assert!(units[0].ends_with(": Second"), "{units:?}");
}

#[test]
fn only_the_sheets_of_the_workbook_count() {
    let more = concat!(
        r#" x:id="99" xmlns:x="urn:x"><extLst><ext xmlns:x="urn:x"><x:sheet name="Other"/>"#,
        r#"</ext></extLst></sheet><sheet name="B" r:id="r1""#,
    );
    let cells = data(&[row(1, "", &[("A", 0)])]);
    let file = workbook(Some("<si><t>Text</t></si>"), &[("A", more, &cells)]);
    // Two sheets in the same part are one, with the last name.
    assert_eq!(units(&file).unwrap(), ["B!A1: Text"]);

    // The namespace can be the one of strict documents.
    let strict = r#" xmlns:r="http://purl.oclc.org/ooxml/officeDocument/relationships""#;
    let file = workbook(Some("<si><t>Text</t></si>"), &[("A", strict, &cells)]);
    assert_eq!(units(&file).unwrap(), ["A!A1: Text"]);
}

#[test]
fn a_small_file_cannot_have_any_amount_of_text() {
    let name = "x".repeat(1_000_000);
    let cells = "<c t=\"str\"><v>a</v></c>".repeat(1_100);
    let cells = format!("<sheetData><row>{cells}</row></sheetData>");
    let error = units(&workbook(None, &[(&name, "", &cells)])).unwrap_err();
    assert!(error.to_string().contains("too much text"), "{error}");
}

#[path = "excel/columns.rs"]
mod columns;
#[path = "excel/merge.rs"]
mod merge;
#[path = "excel/options.rs"]
mod options;
