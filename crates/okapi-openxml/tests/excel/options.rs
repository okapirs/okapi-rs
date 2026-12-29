//! The options of the filter for Excel documents. All of them are checked against Tikal in
//! `oracle`.

use okapi_core::{FilterError, IssueKind, Params, UnitMeta};
use okapi_openxml::{ExcelConfig, ExcelFilter, Package, PackageError, PartEvent, Selection};

use super::merge::{Merged, merge_with, workbook_with_table};
use super::{
    CHART, EXCEL, HIDDEN, HIDDEN_SHEET, NAMESPACES, STRINGS, WORKBOOK, data, row, workbook,
    workbook_with,
};

fn config(options: &[&str]) -> Result<ExcelConfig, FilterError> {
    let params = format!("#v1\n{}\n", options.join("\n"));
    ExcelConfig::from_params(&Params::parse(&params))
}

pub fn filter(options: &[&str]) -> ExcelFilter {
    ExcelFilter::with_config(config(options).unwrap()).unwrap()
}

/// Options for worksheets with some names, as keys and values.
pub fn sheets(all: &[(&str, &[(&str, &str)])]) -> String {
    let mut options = format!("worksheetConfigurations.number.i={}", all.len());
    for (number, (name, sheet)) in all.iter().enumerate() {
        for (key, value) in [("namePattern", *name)].iter().chain(*sheet) {
            options += &format!("\nworksheetConfigurations.{number}.{key}={value}");
        }
    }
    options
}

fn sizes(meta: &UnitMeta) -> String {
    let sizes = [
        ("min", &meta.min_width),
        ("max", &meta.max_width),
        ("low", &meta.min_height),
        ("high", &meta.max_height),
    ];
    let sizes = sizes
        .iter()
        .filter_map(|(name, size)| Some(format!(" {name} {}", size.as_deref()?)));
    let unit = meta.size_unit.as_deref().unwrap_or_default();
    format!("{} {unit}", sizes.collect::<String>())
}

/// The groups with what is known about them, and the units, one in a line.
fn try_to_read(filter: &ExcelFilter, file: &[u8]) -> Result<Vec<String>, PackageError> {
    let mut lines = Vec::new();
    filter.extract(&Package::new(file)?, &mut |event| match event {
        PartEvent::StartGroup(group) => {
            let id = group.id.to_string();
            let mut line = format!("{} {}", id.split_once('-').unwrap().1, group.name.unwrap());
            if let Some(meta) = group.meta {
                if let Some(group) = &meta.context {
                    for (name, value) in &group.context {
                        line += &format!(" [{name}={value}]");
                    }
                }
                for note in &meta.notes {
                    line += &format!(" ({note})");
                }
            }
            lines.push(line);
        }
        PartEvent::TextUnit(unit) => {
            let name = unit.name.unwrap_or_else(|| {
                let id = unit.id.to_string();
                id.split_once('-').unwrap().1.to_owned().into()
            });
            let sizes = unit.meta.as_deref().map(sizes).unwrap_or_default();
            lines.push(format!("{name}: {}{sizes}", unit.source.text));
        }
        PartEvent::StartPart(_) | PartEvent::EndGroup => {}
    })?;
    Ok(lines)
}

fn read(filter: &ExcelFilter, file: &[u8]) -> Vec<String> {
    try_to_read(filter, file).unwrap()
}

/// The units without the groups.
pub fn units(filter: &ExcelFilter, file: &[u8]) -> Vec<String> {
    let mut lines = read(filter, file);
    lines.retain(|line| line.contains(": "));
    lines
}

pub fn merge(filter: &ExcelFilter, file: &[u8], targets: &[&str]) -> Merged {
    merge_with(filter, "pl", file, targets)
}

/// A cell with a style and a value.
pub fn cell(place: &str, kind: &str, style: u32, value: &str) -> String {
    format!(r#"<c r="{place}" s="{style}" t="{kind}"><v>{value}</v></c>"#)
}

fn sheet_of(cells: &[String]) -> String {
    format!(
        r#"<sheetData><row r="1">{}</row></sheetData>"#,
        cells.concat()
    )
}

/// A workbook with styles. Its cell formats are the numbers of a format for numbers, a font, a
/// background and a style.
pub fn workbook_with_styles(
    strings: &str,
    sheet: &str,
    formats: &[[u32; 4]],
    after_sheets: &str,
) -> Vec<u8> {
    // An extension changes nothing for the others.
    let extension = "<extLst><ext><xf/><cellStyle name=\"Note 1\"/></ext></extLst>";
    let formats = formats.iter().map(|[number, font, fill, style]| {
        format!(
            r#"<xf numFmtId="{number}" fontId="{font}" fillId="{fill}" xfId="{style}">{extension}</xf>"#
        )
    });
    let styles = format!(
        concat!(
            "<styleSheet{}>",
            r#"<numFmts><numFmt numFmtId="170" formatCode="d\.m\.yyyy"/></numFmts>"#,
            r#"<fonts><font><extLst><ext><font><color rgb="FFFF0000"/></font></ext></extLst></font><font><color rgb="FFFF0000"/></font><font><color theme="4"/></font></fonts>"#,
            r#"<fills><fill/><fill><patternFill><fgColor indexed="5"/></patternFill></fill></fills>"#,
            "<cellXfs>{}</cellXfs>",
            r#"<cellStyles><cellStyle name="Normal" xfId="0">{}</cellStyle>"#,
            r#"<cellStyle name="Note 1" xfId="1"/>"#,
            r#"<cellStyle name="My Note 1" xfId="2"/></cellStyles></styleSheet>"#,
        ),
        NAMESPACES,
        formats.collect::<String>(),
        extension
    );
    let theme = format!(
        concat!(
            "<a:theme{}><a:themeElements><a:clrScheme>",
            "<a:dk1/><a:lt1/><a:dk2/><a:lt2/>",
            r#"<a:accent1><a:srgbClr val="4472c4"/></a:accent1>"#,
            "</a:clrScheme></a:themeElements></a:theme>"
        ),
        NAMESPACES
    );
    let parts = [
        ("xl/styles.xml", &*format!("{EXCEL}.styles+xml"), &*styles),
        (
            "xl/theme.xml",
            "application/vnd.openxmlformats-officedocument.theme+xml",
            &theme,
        ),
        (WORKBOOK, "", after_sheets),
    ];
    workbook_with(Some(strings), &[("s", "", sheet)], &parts, &[])
}

#[test]
fn options_have_the_defaults_of_okapi() {
    assert_eq!(config(&[]).unwrap(), ExcelConfig::default());
    let options = sheets(&[
        (
            "a.*",
            &[("excludedRows", " 1,2, 30"), ("excludedColumns", "A, AB,")],
        ),
        ("b", &[("targetColumnsMaxCharacters", "10,C:20")]),
    ]);
    let read = config(&[
        "excelStylesExcluded.b=false",
        "excelStyleConfigurations.number.i=1",
        "excelStyleConfigurations.0.namePattern=Good",
        &options,
    ]);
    let read = read.unwrap();
    assert_eq!(read.cell_styles, Selection::Only(vec!["Good".to_owned()]));
    let [first, second] = &read.worksheets[..] else {
        panic!("{read:?}");
    };
    assert_eq!((&*first.name, &*second.name), ("a.*", "b"));
    assert_eq!(first.excluded_rows, [1, 2, 30]);
    assert_eq!(first.excluded_columns, ["A", "AB"]);
    assert_eq!(second.max_characters, ["10", "C:20"]);
}

#[test]
fn wrong_options_are_errors() {
    let error = config(&[&sheets(&[("a", &[("excludedRows", "1,x")])])]);
    assert!(error.unwrap_err().to_string().contains("the row 'x'"));
    let pattern = config(&[&sheets(&[("(", &[])])]).unwrap();
    assert!(ExcelFilter::with_config(pattern).is_err());
}

#[test]
fn hidden_cells_can_be_translated() {
    let columns = r#"<cols><col min="2" max="2" hidden="1"/></cols>"#;
    let rows = [
        row(1, "", &[("A", 0), ("B", 0)]),
        row(2, HIDDEN, &[("A", 0)]),
    ];
    let visible = format!("{columns}{}", data(&rows));
    let hidden = data(&[row(1, "", &[("A", 2)])]);
    let sheets = [("a", "", &*visible), ("b", HIDDEN_SHEET, &hidden)];
    let file = workbook(Some(STRINGS), &sheets);
    let all = ["a!A1: zero", "a!B1: zero", "a!A2: zero", "b!A1: two"];
    assert_eq!(units(&filter(&[]), &file), all[..1]);
    let filter = filter(&["bPreferenceTranslateExcelHidden.b=true"]);
    assert_eq!(units(&filter, &file), all);
    let merged = merge(&filter, &file, &["zero", "nic", "zero", "dwa"]);
    assert_eq!(
        units(&filter, &merged.file)[1..],
        ["a!B1: nic", "a!A2: zero", "b!A1: dwa"]
    );
}

#[test]
fn worksheets_rows_and_columns_can_be_left_out() {
    let sheet = data(&[
        row(1, "", &[("A", 0), ("B", 0), ("AB", 0)]),
        row(2, "", &[("A", 0), ("B", 0)]),
    ]);
    let all = ["One", "Two", "One more"].map(|name| (name, "", &*sheet));
    let file = workbook(Some(STRINGS), &all);
    let rows = ("One.*", &[("excludedRows", "1")][..]);
    let columns = ("One|Three", &[("excludedColumns", "B,AB")][..]);
    let read = |options: &[&str]| {
        let units = units(&filter(options), &file).into_iter();
        let units = units.map(|unit| unit.strip_suffix(": zero").unwrap().to_owned());
        units.collect::<Vec<_>>()
    };
    let two = ["Two!A1", "Two!B1", "Two!AB1", "Two!A2", "Two!B2"];
    let more = ["One more!A2", "One more!B2"];
    let options = sheets(&[rows, columns]);
    assert_eq!(read(&[&options]), [&["One!A2"], &two[..], &more].concat());
    let only = "extractExcelWorksheetsExplicitlySpecified.b=true";
    assert_eq!(read(&[&options, only]), [&["One!A2"], &more[..]].concat());
    // Without any, nothing is left.
    assert_eq!(read(&[only]), [""; 0]);
}

#[test]
fn drawings_belong_to_their_worksheets() {
    let chart = format!("<c{NAMESPACES}><a:p><a:r><a:t>title</a:t></a:r></a:p></c>");
    let parts = [
        ("xl/drawing1.xml", "application/xml", "<d/>"),
        ("xl/chart1.xml", CHART, &chart),
    ];
    let relationships = [
        ("xl/sheet1.xml", "drawing", "drawing1.xml"),
        ("xl/drawing1.xml", "chart", "chart1.xml"),
    ];
    let options = [
        "extractExcelWorksheetsExplicitlySpecified.b=true",
        "bPreferenceTranslateExcelHidden.b=true",
        &sheets(&[("b", &[])]),
    ];
    let count = |name, state, options: &[&str]| {
        let file = workbook_with(None, &[(name, state, "")], &parts, &relationships);
        units(&filter(options), &file).len()
    };
    assert_eq!(count("a", "", &[]), 1);
    assert_eq!(count("a", HIDDEN_SHEET, &[]), 0);
    assert_eq!(count("a", HIDDEN_SHEET, &options[1..2]), 1);
    assert_eq!(count("a", "", &options), 0);
    assert_eq!(count("b", "", &options), 1);
}

#[test]
fn styles_of_cells_can_be_left_out() {
    let formats = [[0, 0, 0, 0], [0, 0, 0, 1], [0, 0, 0, 2], [0, 0, 0, 9]];
    let cells = ["A1", "B1", "C1", "D1"];
    let cells = (0..)
        .zip(cells)
        .map(|(style, place)| cell(place, "s", style, "0"));
    let sheet = sheet_of(&cells.collect::<Vec<_>>());
    let file = workbook_with_styles(STRINGS, &sheet, &formats, "");
    let style = [
        "excelStyleConfigurations.number.i=1",
        "excelStyleConfigurations.0.namePattern=Note.*",
        "excelStylesExcluded.b=false",
    ];
    let except = units(&filter(&style[..2]), &file);
    assert_eq!(except, ["s!A1: zero", "s!C1: zero", "s!D1: zero"]);
    assert_eq!(units(&filter(&style), &file), ["s!B1: zero"]);
}

#[test]
fn colors_of_cells_can_be_left_out() {
    // Red text, a yellow background, and text in the first accent of the theme.
    let formats = [[0, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0], [0, 2, 0, 0]];
    let cells = [
        cell("A1", "s", 0, "0"),
        cell("B1", "s", 1, "0"),
        // This string has runs, whose colors count.
        cell("C1", "s", 1, "1"),
        cell("D1", "s", 2, "1"),
        cell("E1", "s", 3, "0"),
        cell("F1", "str", 1, "own"),
    ];
    let file = workbook_with_styles(STRINGS, &sheet_of(&cells), &formats, "");
    let names = |colors: &[&str]| {
        let mut options = vec![format!("tsExcelExcludedColors.i={}", colors.len())];
        let colors = colors.iter().enumerate();
        options.extend(colors.map(|(number, color)| format!("ccc{number}={color}")));
        let options: Vec<_> = options.iter().map(String::as_str).collect();
        let units = units(&filter(&options), &file).into_iter();
        let places = units.map(|unit| unit[2..4].to_owned());
        places.collect::<Vec<_>>().join(" ")
    };
    assert_eq!(names(&[]), "A1 B1 C1 D1 E1 F1");
    assert_eq!(names(&["FF0000"]), "A1 C1 D1 E1 F1");
    assert_eq!(names(&["FFFF00", "4472C4"]), "A1 B1 C1 F1");
}

#[test]
fn runs_can_be_left_out_by_their_color() {
    let run = |color: &str, text: &str| format!("<r><rPr>{color}</rPr><t>{text}</t></r>");
    let red = r#"<color rgb="FFFF0000"/>"#;
    let strings = format!(
        "<si>{}{}</si><si>{}</si><si><t>last</t></si>",
        run("", "black"),
        run(red, "red"),
        run(red, "all red"),
    );
    let sheet = data(&[row(1, "", &[("A", 0), ("B", 1), ("C", 2)])]);
    let file = workbook(Some(&strings), &[("s", "", &sheet)]);
    let filter = filter(&[
        "bPreferenceTranslateWordExcludeColors.b=true",
        "tsWordExcludedColors.i=1",
        "yyy0=FF0000",
    ]);
    let mut ids = Vec::new();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let id = unit.id.to_string();
            ids.push((
                id.split_once('-').unwrap().1.to_owned(),
                unit.source.text.into_owned(),
            ));
        }
    };
    filter
        .extract(&Package::new(&file).unwrap(), &mut sink)
        .unwrap();
    // The string without any other text has a number, but no unit.
    let expected = [("tu1", "black"), ("tu3", "last")];
    assert_eq!(
        ids,
        expected.map(|(id, text)| (id.to_owned(), text.to_owned()))
    );
}

/// A worksheet with headers, metadata and a column for limits.
fn sheet_with_metadata() -> String {
    let rows = [
        [
            cell("A1", "s", 0, "0"),
            cell("B1", "s", 0, "2"),
            String::new(),
        ],
        // A date, and a limit.
        [
            cell("A2", "s", 0, "0"),
            cell("B2", "n", 1, "45000.5"),
            cell("C2", "n", 0, "7"),
        ],
        [
            cell("A3", "s", 0, "2"),
            cell("B3", "b", 0, "1"),
            cell("C3", "s", 0, "3"),
        ],
        [
            cell("A4", "s", 0, "2"),
            cell("B4", "e", 0, "#N/A"),
            String::new(),
        ],
        // These say nothing.
        [
            cell("A5", "s", 0, "2"),
            cell("B5", "s", 0, "4"),
            String::new(),
        ],
    ];
    let rows = (1..).zip(rows);
    let rows = rows.map(|(number, cells)| format!(r#"<row r="{number}">{}</row>"#, cells.concat()));
    data(&rows.collect::<Vec<_>>())
}

const METADATA: &[(&str, &[(&str, &str)])] = &[(
    "s",
    &[
        ("metadataRows", "1"),
        ("metadataColumns", "B"),
        ("targetColumns", "A"),
        ("targetColumnsMaxCharacters", "C:10"),
    ],
)];

#[test]
fn cells_can_say_something_about_others() {
    let strings = format!("{STRINGS}<si><t>A:9:mnw:px,A:20</t></si><si><t> </t></si>");
    let formats = [[0, 0, 0, 0], [170, 0, 0, 0]];
    let file = |after_sheets| {
        workbook_with_styles(&strings, &sheet_with_metadata(), &formats, after_sheets)
    };
    let options = sheets(METADATA);
    let expected = [
        "sg1 s",
        "sg1 1",
        "sg2 2 [two=2023-03-15T12:00:00]",
        "s!A2: zero max 7 char",
        "sg3 3 [two=true]",
        "s!A3: two min 9 max 20 pixel",
        "sg4 4 [two=]",
        "s!A4: two max 10 char",
        "sg5 5",
        "s!A5: two max 10 char",
    ];
    assert_eq!(read(&filter(&[&options]), &file("")), expected);

    // Days can count from 1904.
    let notes = filter(&[&options, "extractExcelMetadataAsNotes.b=true"]);
    let later = read(&notes, &file(r#"<workbookPr date1904="1"/>"#));
    assert_eq!(later[2], "sg2 2 (2027-03-16T12:00:00)");
    assert_eq!(later[4], "sg3 3 (true)");

    // A merge does not write any of this.
    let targets = ["nic", "dwa", "two", "two"];
    let merged = merge(&notes, &file(""), &targets);
    let texts = units(&filter(&[]), &merged.file);
    let expected = [
        "s!A1: zero",
        "s!B1: two",
        "s!A2: nic",
        "s!A3: dwa",
        "s!C3: A:9:mnw:px,A:20",
        "s!A4: two",
        "s!A5: two",
        "s!B5:  ",
    ];
    assert_eq!(texts, expected);
}

#[test]
fn limits_are_for_columns() {
    // A merged cell starts in a row that is left out.
    let rows = [
        row(1, "", &[("A", 0), ("B", 0)]),
        row(2, "", &[("A", 0), ("B", 0)]),
        row(3, "", &[("A", 0), ("B", 0)]),
    ];
    let sheet = data(&rows) + r#"<mergeCells><mergeCell ref="B2:B3"/></mergeCells>"#;
    let file = workbook(Some(STRINGS), &[("s", "", &sheet)]);
    let options = sheets(&[(
        "s",
        &[
            ("excludedRows", "2"),
            ("targetColumns", "A,a,B"),
            ("targetColumnsMaxCharacters", "10,20"),
        ],
    )]);
    let expected = [
        "s!A1: zero max 10 char",
        "s!B1: zero max 20 char",
        "s!B2: zero",
        "s!A3: zero max 10 char",
        "s!B3: zero max 20 char",
    ];
    assert_eq!(units(&filter(&[&options]), &file), expected);
    // If cells share their units, that has a limit too.
    let rows = [row(1, "", &[("A", 0)]), row(2, "", &[("B", 2)])];
    let sheet = data(&rows) + r#"<mergeCells><mergeCell ref="B2:B3"/></mergeCells>"#;
    let file = workbook(Some(STRINGS), &[("s", "", &sheet)]);
    let filter = filter(&[&options, "translateExcelCellsCopied.b=false"]);
    let expected = ["s!A1: zero max 10 char", "s!B2: two max 20 char"];
    assert_eq!(units(&filter, &file), expected);
}

#[test]
fn cells_can_share_their_units() {
    let first = data(&[
        row(1, HIDDEN, &[("A", 0)]),
        row(2, "", &[("A", 2), ("B", 0), ("C", 2)]),
        row(3, "", &[("A", 0), ("B", 1)]),
    ]);
    let second = data(&[row(1, "", &[("A", 0)])]);
    let file = workbook(Some(STRINGS), &[("a", "", &first), ("b", "", &second)]);
    let filter = filter(&["translateExcelCellsCopied.b=false"]);
    let expected = ["a!A2: two", "a!B2: zero", "a!B3: one"];
    assert_eq!(read(&filter, &file), expected);

    let merged = merge(&filter, &file, &["dwa", "nic", "one"]);
    // What is wrong with a unit is not reported for each of its cells.
    let issues = merge(&filter, &file, &["d\u{1}wa", "zero", "one"]).issues;
    assert_eq!(issues, [IssueKind::LostCharacters]);
    let options = ["bPreferenceTranslateExcelHidden.b=true"];
    let expected = [
        // Nobody asked for a translation of this one.
        "a!A1: zero",
        "a!A2: dwa",
        "a!B2: nic",
        "a!C2: dwa",
        "a!A3: nic",
        "a!B3: one",
        "b!A1: nic",
    ];
    assert_eq!(
        units(&super::options::filter(&options), &merged.file),
        expected
    );
}

#[test]
fn headers_that_share_their_units_name_columns() {
    // Both columns are called `Price`, and so is a cell somewhere else.
    let file = workbook_with_table(["Price", "Price2", "x"], ["Sales[Price]", "", ""]);
    let filter = filter(&["translateExcelCellsCopied.b=false"]);
    let texts = units(&filter, &file);
    let targets = texts.iter().map(|unit| {
        let text = unit.split_once(": ").unwrap().1;
        text.replace("Price", "Cena")
    });
    let targets: Vec<_> = targets.collect();
    let targets: Vec<_> = targets.iter().map(String::as_str).collect();
    let merged = merge(&filter, &file, &targets);
    let table = merged.part("xl/table1.xml");
    assert!(
        table.contains(r#"name="Cena""#) && table.contains(r#"name="Cena2""#),
        "{table}"
    );
    assert!(!table.contains("Price"), "{table}");
    let formulas = merged.part("xl/sheet1.xml");
    assert!(formulas.contains("Sales[Cena]"), "{formulas}");
}

#[test]
fn drawings_diagrams_and_links_can_be_translated() {
    let shape = |name: &str, text: &str| {
        format!(
            concat!(
                r#"<d{}><nvPicPr><cNvPr id="1" name="{}" descr="a description"/></nvPicPr>"#,
                "<a:p><a:r><a:t>{}</a:t></a:r></a:p></d>"
            ),
            NAMESPACES, name, text
        )
    };
    let (drawing, diagram) = (
        shape("Picture", "in a shape"),
        shape("Node", "in a diagram"),
    );
    let office = "application/vnd.openxmlformats-officedocument";
    let parts = [
        (
            "xl/drawing1.xml",
            &*format!("{office}.drawing+xml"),
            &*drawing,
        ),
        (
            "xl/data1.xml",
            &format!("{office}.drawingml.diagramData+xml"),
            &diagram,
        ),
    ];
    let relationships = [
        ("xl/sheet1.xml", "drawing", "drawing1.xml"),
        ("xl/drawing1.xml", "diagramData", "data1.xml"),
    ];
    let file = workbook_with(None, &[("a", "", "")], &parts, &relationships);
    assert_eq!(units(&filter(&[]), &file), [""; 0]);
    let all = filter(&[
        "bPreferenceTranslateExcelDrawings.b=true",
        "bPreferenceTranslateExcelDiagramData.b=true",
    ]);
    let texts = units(&all, &file);
    let texts: Vec<_> = texts
        .iter()
        .map(|unit| unit.split_once(": ").unwrap().1)
        .collect();
    assert!(
        texts.contains(&"in a shape") && texts.contains(&"in a diagram"),
        "{texts:?}"
    );
    let pictures = |options: [&str; 2]| {
        let drawings = "bPreferenceTranslateExcelDrawings.b=true";
        units(&filter(&[drawings, options[0], options[1]]), &file)
    };
    let (name, description) = (
        "translatePowerpointGraphicName.b=false",
        "translatePowerpointGraphicDescription.b=true",
    );
    assert!(texts.contains(&"Picture") && !texts.contains(&"a description"));
    let only = pictures([name, description]);
    let expected = ["dp2-sub1: a description", "tu1: in a shape"];
    assert_eq!(only.len(), 2, "{only:?}");
    assert!(
        only.iter()
            .zip(expected)
            .all(|(unit, end)| unit.ends_with(end)),
        "{only:?}"
    );
    let targets: Vec<_> = texts.iter().map(|text| text.replace("in a", "w")).collect();
    let targets: Vec<_> = targets.iter().map(String::as_str).collect();
    let merged = merge(&all, &file, &targets);
    assert!(merged.part("xl/drawing1.xml").contains(">w shape<"));
    assert!(merged.part("xl/data1.xml").contains(">w diagram<"));
}

/// A workbook with three sheets, and all that refers to them by `names`: as they are in
/// formulas, and as they are elsewhere.
fn workbook_with_references(quoted: [&str; 2], plain: [&str; 2]) -> Vec<u8> {
    let ([data_sheet, other], [data_name, other_name]) = (quoted, plain);
    let cell = format!("<c r=\"A1\"><f>SUM({data_sheet}!A1,Last!A1)</f><v>1</v></c>");
    let sheet = data(&[format!("<row r=\"1\">{cell}</row>")])
        + &format!(
            concat!(
                "<conditionalFormatting><cfRule><colorScale>",
                "<cfvo type=\"formula\" val=\"{}!$A$1\"/></colorScale></cfRule></conditionalFormatting>",
                "<dataValidations><dataValidation><formula1>{}!$A$1:$A$3</formula1></dataValidation>",
                "</dataValidations><hyperlinks><hyperlink ref=\"A1\" location=\"{}!A1\"/></hyperlinks>",
            ),
            other, data_sheet, other
        );
    let chart = format!(
        "<c{NAMESPACES}><ser><tx><strRef><f>{data_sheet}!$A$1</f></strRef></tx></ser>\
        <pivotSource><name>[a.xlsx]{data_name}!P</name></pivotSource></c>"
    );
    let cache = format!(
        "<pivotCacheDefinition{NAMESPACES}><cacheSource type=\"worksheet\">\
        <worksheetSource ref=\"A1:B3\" sheet=\"{data_name}\"/></cacheSource></pivotCacheDefinition>"
    );
    let names =
        format!("<definedNames><definedName name=\"n\">{other}!$A$1</definedName></definedNames>");
    let parts = [
        ("xl/chart1.xml", CHART, &*chart),
        (
            "xl/cache1.xml",
            &format!("{EXCEL}.pivotCacheDefinition+xml"),
            &cache,
        ),
        (WORKBOOK, "", &names),
    ];
    let sheets = [
        (data_name, "", &*sheet),
        (other_name, HIDDEN_SHEET, ""),
        ("Last", "", ""),
    ];
    workbook_with(None, &sheets, &parts, &[])
}

#[test]
fn names_of_worksheets_can_be_translated() {
    let file = workbook_with_references(["Data", "'My sheet'"], ["Data", "My sheet"]);
    let names = "bPreferenceTranslateExcelSheetNames.b=true";
    assert_eq!(units(&filter(&[]), &file), [""; 0]);
    let shown = units(&filter(&[names]), &file);
    assert_eq!(shown, ["tu1: Data", "tu2: Last"]);
    let filter = filter(&[names, "bPreferenceTranslateExcelHidden.b=true"]);
    let all = units(&filter, &file);
    assert_eq!(all, ["tu1: Data", "tu2: My sheet", "tu3: Last"]);

    let same = merge(&filter, &file, &["Data", "My sheet", "Last"]);
    assert!(same.file == file);
    let merged = merge(&filter, &file, &["Dane & co", "Mój", "Last"]);
    assert_eq!(merged.issues, []);
    let expected = workbook_with_references(["'Dane &amp; co'", "'Mój'"], ["Dane &amp; co", "Mój"]);
    let expected = Package::new(&expected).unwrap();
    for part in ["xl/sheet1.xml", "xl/chart1.xml", "xl/cache1.xml", WORKBOOK] {
        let expected = expected.read(part).unwrap().text;
        let part = merged.part(part).replace("&apos;", "'");
        assert_eq!(part.replace("<calcPr fullCalcOnLoad=\"1\"/>", ""), expected);
    }
}

/// Parts of a workbook that refer to a worksheet: `NAME` alone, with quotes in a `FORMULA`, and in
/// the address of a `LINK`. What is about another document has the old name.
fn workbook_with_other_references(name: &str, formula: &str, link: &str) -> Vec<u8> {
    let sheet = concat!(
        "<hyperlinks><hyperlink ref=\"A1\" location=\"FORMULA!A1\"/>",
        "<hyperlink ref=\"A2\" r:id=\"r0\" location=\"Data!A1\"/></hyperlinks>",
        "<dataConsolidate><dataRefs><dataRef ref=\"A1:B2\" sheet=\"NAME\"/>",
        "<dataRef ref=\"A1:B2\" sheet=\"Data\" r:id=\"r0\"/></dataRefs></dataConsolidate>",
        "<controls><control name=\"c\"><controlPr r:id=\"r1\" linkedCell=\"FORMULA!$A$1\" ",
        "listFillRange=\"FORMULA!$A$1:$A$3\"/></control></controls>",
        "<extLst><ext xmlns:x14=\"x14\" xmlns:xm=\"xm\"><x14:dataValidation><x14:formula1>",
        "<xm:f>FORMULA!$A$1:$A$3</xm:f></x14:formula1><xm:sqref>A1</xm:sqref></x14:dataValidation>",
        "<x14:sparkline><xm:f>FORMULA!A1:C1</xm:f></x14:sparkline></ext></extLst>",
    );
    let parts = [
        (
            "xl/table1.xml",
            format!("{EXCEL}.table+xml"),
            "<table name=\"T\" ref=\"A1:A2\"><tableColumns><tableColumn name=\"a\">\
            <calculatedColumnFormula>FORMULA!A1</calculatedColumnFormula></tableColumn>\
            </tableColumns></table>",
        ),
        (
            "xl/drawing1.xml",
            "application/vnd.openxmlformats-officedocument.drawing+xml".to_owned(),
            "<wsDr><sp textlink=\"FORMULA!$A$1\"/><ext><cameraTool cellRange=\"FORMULA!$A$1:$C$5\" \
            spid=\"_x0000_s1025\"/></ext></wsDr>",
        ),
        (
            "xl/vmlDrawing1.vml",
            "application/vnd.openxmlformats-officedocument.vmlDrawing".to_owned(),
            "<xml><ClientData><FmlaLink>FORMULA!$A$1</FmlaLink><FmlaPict>FORMULA!$A$1</FmlaPict>\
            </ClientData></xml>",
        ),
        (
            "xl/control1.xml",
            "application/vnd.ms-excel.controlproperties+xml".to_owned(),
            "<formControlPr fmlaLink=\"FORMULA!$A$1\" fmlaRange=\"FORMULA!$A$1:$A$3\"/>",
        ),
        (
            "xl/macro1.xml",
            "application/vnd.ms-excel.macrosheet+xml".to_owned(),
            "<macrosheet><sheetData><row><c><f>FORMULA!A1</f></c></row></sheetData></macrosheet>",
        ),
        (
            "xl/cache1.xml",
            format!("{EXCEL}.pivotCacheDefinition+xml"),
            "<pivotCacheDefinition xmlns:r=\"r\"><cacheSource><consolidation><rangeSets>\
            <rangeSet ref=\"A1:B2\" sheet=\"NAME\"/><rangeSet ref=\"A1\" sheet=\"Data\" r:id=\"r1\"/>\
            </rangeSets></consolidation></cacheSource></pivotCacheDefinition>",
        ),
    ];
    let filled = |text: &str| text.replace("NAME", name).replace("FORMULA", formula);
    let sheet = filled(sheet);
    let parts = parts.map(|(part, kind, xml)| (part, kind, filled(xml)));
    let parts = parts
        .each_ref()
        .map(|(part, kind, xml)| (*part, &**kind, &**xml));
    let relationships = [
        ("xl/sheet1.xml", "table", "table1.xml"),
        ("xl/drawing1.xml", "hyperlink", link),
    ];
    let sheets = [(name, "", &*sheet), ("0", "", "")];
    workbook_with(None, &sheets, &parts, &relationships)
}

#[test]
fn other_parts_follow_the_names_of_worksheets() {
    let file = workbook_with_other_references("Data", "Data", "#Data!A1");
    let filter = filter(&["bPreferenceTranslateExcelSheetNames.b=true"]);
    let merged = merge(&filter, &file, &["Moje dane", "0"]);
    assert_eq!(merged.issues, []);
    let expected = workbook_with_other_references("Moje dane", "'Moje dane'", "#'Moje%20dane'!A1");
    let expected = Package::new(&expected).unwrap();
    for part in [
        "xl/sheet1.xml",
        "xl/table1.xml",
        "xl/_rels/drawing1.xml.rels",
        "xl/drawing1.xml",
        "xl/vmlDrawing1.vml",
        "xl/control1.xml",
        "xl/macro1.xml",
        "xl/cache1.xml",
        WORKBOOK,
    ] {
        let expected = expected.read(part).unwrap().text;
        assert_eq!(merged.part(part).replace("&apos;", "'"), expected);
    }
}

#[test]
fn names_of_worksheets_change_once_in_parts_with_two_entries() {
    let chart = |sheet| format!("<c{NAMESPACES}><f>{sheet}!$A$1</f></c>");
    let (first, last) = (chart("b"), chart("a"));
    let parts = [
        ("xl/chart1.xml", CHART, &*first),
        ("xl/chart1.xml", CHART, &*last),
    ];
    let file = workbook_with(None, &[("a", "", ""), ("b", "", "")], &parts, &[]);
    let filter = filter(&["bPreferenceTranslateExcelSheetNames.b=true"]);
    let merged = merge(&filter, &file, &["b", "a"]);
    let chart = merged.part("xl/chart1.xml").replace("&apos;", "'");
    assert!(chart.contains("<f>'b'!$A$1</f>"), "{chart}");
    let package = Package::new(&merged.file).unwrap();
    assert_eq!(
        package
            .parts()
            .filter(|part| *part == "xl/chart1.xml")
            .count(),
        1
    );
    // The other entry is as it was.
    let entries = package.archive().entries().iter().enumerate();
    let charts = entries.filter(|(_, entry)| entry.name() == "xl/chart1.xml");
    let first_chart = charts
        .map(|(index, _)| package.archive().read(index).unwrap())
        .next();
    assert_eq!(first_chart.as_deref(), Some(first.as_bytes()));
}

#[test]
fn worksheets_have_names_that_excel_allows() {
    let sheets = [("a", "", ""), ("b", "", ""), ("c", "", "")];
    let file = workbook(None, &sheets);
    let filter = filter(&["bPreferenceTranslateExcelSheetNames.b=true"]);
    let names = |targets: &[&str]| {
        let merged = merge(&filter, &file, targets);
        let workbook = merged.part(WORKBOOK);
        let names = workbook.split("<sheet name=\"").skip(1);
        let names = names.map(|rest| rest.split_once('"').unwrap().0.to_owned());
        (names.collect::<Vec<_>>(), merged.issues)
    };
    let long = "x".repeat(31);
    let (new, issues) = names(&[&long, &long.to_uppercase(), "C"]);
    assert_eq!(new, [long.clone(), "X".repeat(30) + "2", "C".to_owned()]);
    assert_eq!(issues, [IssueKind::NumberAdded]);
    // In a broken file, two can have the same name. Links lead to the first one.
    let link = r#"<hyperlinks><hyperlink ref="A1" location="a!A1"/></hyperlinks>"#;
    let twice = workbook(None, &[("a", "", link), ("A", "", "")]);
    for (targets, place) in [(["b", "c"], "'b'!A1"), (["a", "c"], "a!A1")] {
        let merged = merge(&filter, &twice, &targets);
        let expected = [
            format!("tu1: {}", targets[0]),
            format!("tu2: {}", targets[1]),
        ];
        assert_eq!(units(&filter, &merged.file), expected);
        let sheet = merged.part("xl/sheet1.xml").replace("&apos;", "'");
        assert!(sheet.contains(place), "{sheet}");
    }
    // Names can change places, and a name that stays is taken.
    let (new, issues) = names(&["b", "a", "c"]);
    assert_eq!(
        (new, issues),
        (vec!["b".into(), "a".into(), "c".into()], vec![])
    );
    let (new, issues) = names(&["B", "b", "c"]);
    assert_eq!(
        (new, issues),
        (
            vec!["B2".into(), "b".into(), "c".into()],
            vec![IssueKind::NumberAdded]
        )
    );
    let (new, issues) = names(&["C", "a/b", "c"]);
    assert_eq!(new, ["C2", "b", "c"]);
    assert_eq!(issues, [IssueKind::NotWritten, IssueKind::NumberAdded]);
}

#[test]
fn addresses_of_links_can_be_translated() {
    let sheet = data(&[row(1, "", &[("A", 0)])]);
    let sheets = [("a", "", &*sheet)];
    let links = [(
        "xl/sheet1.xml",
        "hyperlink",
        "http://x.example/?a&amp;b\" TargetMode=\"External",
    )];
    let file = workbook_with(Some(STRINGS), &sheets, &[], &links);
    let filter = filter(&["bExtractExternalHyperlinks.b=true"]);
    let texts = units(&filter, &file);
    assert_eq!(texts.len(), 2);
    assert!(
        texts[1].ends_with(": http://x.example/?a&amp;b"),
        "{texts:?}"
    );
    let merged = merge(&filter, &file, &["zero", "http://y.example/?c&amp;d"]);
    let links = merged.part("xl/_rels/sheet1.xml.rels");
    assert!(
        links.contains(r#"Target="http://y.example/?c&amp;d""#),
        "{links}"
    );
}

#[test]
fn rules_find_codes_in_cells() {
    let strings = concat!(
        "<si><t>Hello {name}</t></si>",
        "<si><t>{only}</t></si>",
        "<si><r><t>{only}</t></r></si>",
        "<si><t>last</t></si>",
    );
    let sheet = data(&[row(1, "", &[("A", 0), ("B", 1), ("C", 2), ("D", 3)])]);
    let file = workbook(Some(strings), &[("s", "", &sheet)]);
    let filter = filter(&[
        "useCodeFinder.b=true",
        "codeFinderRules.count.i=1",
        r"codeFinderRules.rule0=\{[^}]*\}",
    ]);
    // A string with runs has no unit if all of its text is in codes, as in Okapi.
    let expected = ["s!A1: Hello ", "s!B1: ", "s!D1: last"];
    assert_eq!(units(&filter, &file), expected);
    let merged = merge(&filter, &file, &["Witaj ", "", "last"]);
    let strings = merged.content("xl/sharedStrings.xml");
    assert!(
        strings.starts_with("<si><t>Witaj {name}</t></si><si><t>{only}</t>"),
        "{strings}"
    );
}

#[test]
fn tracked_changes_can_be_an_error() {
    let sheet = data(&[row(1, "", &[("A", 0)])]);
    let headers = |reviewed: &str| {
        format!(r#"<headers{NAMESPACES}><header guid="x" r:id="r0">{reviewed}</header></headers>"#)
    };
    let log = format!(r#"<revisions{NAMESPACES}><rcc rId="1"/><rcv/></revisions>"#);
    let file = |reviewed: &str| {
        let headers = headers(reviewed);
        let parts = [
            ("xl/headers.xml", "application/xml", &*headers),
            ("xl/log1.xml", "application/xml", &log),
        ];
        let relationships = [("xl/headers.xml", "revisionLog", "log1.xml")];
        let sheets = [("a", "", &*sheet)];
        // The list of the workbook itself has the one for the headers.
        super::workbook_with_more(
            Some(STRINGS),
            &sheets,
            &parts,
            &relationships,
            &[("revisionHeaders", "headers.xml")],
        )
    };
    let strict = filter(&["bPreferenceAutomaticallyAcceptRevisions.b=false"]);
    let error = try_to_read(&strict, &file("")).unwrap_err().to_string();
    assert!(error.contains("tracked changes"), "{error}");
    let reviewed = r#"<reviewedList><reviewed rId="1"/></reviewedList>"#;
    assert_eq!(units(&strict, &file(reviewed)), ["a!A1: zero"]);
    assert_eq!(units(&filter(&[]), &file("")), ["a!A1: zero"]);
}
