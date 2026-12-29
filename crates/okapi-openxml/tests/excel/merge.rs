//! Translations in Excel documents.

use okapi_core::{IssueKind, MergeReport, TextFragment, TranslatedUnit, Translations};
use okapi_openxml::{ExcelFilter, Package, PackageError, PartEvent};

use super::{
    CHART, EXCEL, HIDDEN_SHEET, NAMESPACES, STRINGS, WORKBOOK, data, row, workbook, workbook_with,
};

pub struct Merged {
    pub file: Vec<u8>,
    pub issues: Vec<IssueKind>,
}

impl Merged {
    pub fn part(&self, name: &str) -> String {
        Package::new(&self.file).unwrap().read(name).unwrap().text
    }

    /// What is in the root element of a part.
    pub fn content(&self, name: &str) -> String {
        let xml = self.part(name);
        let start = xml.find('>').unwrap() + 1;
        xml[start..xml.rfind("</").unwrap()].to_owned()
    }
}

/// Merges `targets` for the units of a file, from English to `language`. Codes are those of
/// the source, at the same places.
fn try_to_merge(
    filter: &ExcelFilter,
    language: &str,
    file: &[u8],
    targets: &[&str],
) -> Result<(Vec<u8>, MergeReport), PackageError> {
    let package = Package::new(file).unwrap();
    let mut translations = Translations {
        source_language: Some("en".to_owned()),
        target_language: Some(language.to_owned()),
        ..Translations::default()
    };
    let mut targets = targets.iter();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let source = unit.source.into_owned();
            let target = TextFragment {
                text: targets.next().expect("too few targets").to_string().into(),
                ..source.clone()
            };
            let target = Some(target);
            let translated = TranslatedUnit { source, target };
            translations.units.insert(unit.id.to_string(), translated);
        }
    };
    filter.extract(&package, &mut sink).unwrap();
    assert_eq!(targets.next(), None);
    filter.merge(&package, &translations)
}

pub fn merge_with(filter: &ExcelFilter, language: &str, file: &[u8], targets: &[&str]) -> Merged {
    let (file, report) = try_to_merge(filter, language, file, targets).unwrap();
    let issues = report.issues.into_iter().map(|issue| issue.kind).collect();
    Merged { file, issues }
}

fn merge_to(language: &str, file: &[u8], targets: &[&str]) -> Merged {
    merge_with(&ExcelFilter::new(), language, file, targets)
}

fn merge(file: &[u8], targets: &[&str]) -> Merged {
    merge_to("pl", file, targets)
}

const SHARED: &str = "xl/sharedStrings.xml";

#[test]
fn a_string_changes_in_its_place_if_all_cells_agree() {
    let rows = [
        row(1, "", &[("A", 0), ("B", 2)]),
        row(2, "", &[("A", 0), ("B", 1)]),
    ];
    let sheet = data(&rows);
    let file = workbook(Some(STRINGS), &[("s", "", &sheet)]);
    assert!(merge(&file, &["zero", "two", "zero", "one"]).file == file);

    let merged = merge(&file, &["nic", "two", "nic", "xyz"]);
    // Where the reading of a word was is not known in its translation.
    let expected = concat!(
        "<si><t>nic</t></si>",
        "<si><r><t>xy</t></r><r><rPr><b/></rPr><t>z</t></r></si>",
        "<si><t>two</t></si>",
    );
    assert_eq!(merged.content(SHARED), expected);
    assert_eq!(merged.content("xl/sheet1.xml"), sheet);
    assert_eq!(merged.issues, []);
}

#[test]
fn different_translations_of_a_string_are_new_strings() {
    let rows = [
        row(1, "", &[("A", 0), ("B", 0)]),
        row(2, "", &[("A", 0), ("B", 0)]),
    ];
    let strings = "<si><t>zero</t></si><!-- end -->";
    let file = workbook(Some(strings), &[("s", "", &data(&rows))]);
    let merged = merge(&file, &["nic", "zero", "nul", "nic"]);
    let expected =
        "<si><t>zero</t></si><si><t>nic</t></si><si><t>nul</t></si><!-- end -->".to_owned();
    assert_eq!(merged.content(SHARED), expected);
    let rows = [
        row(1, "", &[("A", 1), ("B", 0)]),
        row(2, "", &[("A", 2), ("B", 1)]),
    ];
    assert_eq!(merged.content("xl/sheet1.xml"), data(&rows));

    let merged = merge(&file, &["nic", "nul", "nic", "nic"]);
    let expected = "<si><t>nic</t></si><si><t>nul</t></si><!-- end -->";
    assert_eq!(merged.content(SHARED), expected);
}

#[test]
fn a_cell_without_its_string_gets_no_other_one() {
    let sheet = |numbers: [u32; 4]| {
        let cells: Vec<_> = ["A", "B", "C", "D"].into_iter().zip(numbers).collect();
        data(&[row(1, "", &cells)])
    };
    let file = workbook(
        Some("<si><t>a</t></si>"),
        &[("s", "", &sheet([0, 0, 0, 1]))],
    );
    let merged = merge(&file, &["a", "b", "c"]);
    let expected = "<si><t>a</t></si><si/><si><t>b</t></si><si><t>c</t></si>";
    assert_eq!(merged.content(SHARED), expected);
    assert_eq!(merged.content("xl/sheet1.xml"), sheet([0, 2, 3, 1]));
}

#[test]
fn many_missing_strings_do_not_take_all_of_the_memory() {
    let prefix = "x".repeat(60_000);
    let string = format!("<{prefix}:si xmlns:{prefix}=\"x\"><t>a</t></{prefix}:si>");
    let cells: Vec<_> = (1..1_000).map(|number| ("B", number)).collect();
    let rows = [row(1, "", &[("A", 0), ("B", 0)])];
    let missing = cells.iter().map(|cell| row(2, "", &[*cell]));
    let rows: Vec<_> = rows.into_iter().chain(missing).collect();
    let file = workbook(Some(&string), &[("s", "", &data(&rows))]);
    assert!(try_to_merge(&ExcelFilter::new(), "pl", &file, &["a", "b"]).is_err());
}

#[test]
fn hidden_cells_keep_their_strings() {
    let cells = data(&[row(1, "", &[("A", 0)])]);
    let sheets = [("a", "", &*cells), ("b", HIDDEN_SHEET, &*cells)];
    let merged = merge(&workbook(Some(STRINGS), &sheets), &["nic"]);
    let strings = merged.content(SHARED);
    assert_eq!(strings, format!("{STRINGS}<si><t>nic</t></si>"));
    assert_eq!(merged.content("xl/sheet1.xml"), cells.replace(">0<", ">3<"));
    assert_eq!(merged.content("xl/sheet2.xml"), cells);
}

#[test]
fn the_number_of_a_string_can_be_written_in_odd_ways() {
    let cells = "<c r='A1' t='s'><v x='>'>&#48;</v></c><c r='B1' t='s'><v><![CDATA[0]]></v></c>";
    let sheet = format!("<sheetData><row r='1'>{cells}</row></sheetData>");
    let file = workbook(Some(STRINGS), &[("s", "", &sheet)]);
    let merged = merge(&file, &["nic", "nul"]);
    let expected = sheet.replace("<![CDATA[0]]>", "3");
    assert_eq!(merged.content("xl/sheet1.xml"), expected);
    let strings = STRINGS.replace("zero", "nic") + "<si><t>nul</t></si>";
    assert_eq!(merged.content(SHARED), strings);
}

#[test]
fn the_tag_of_a_value_stays() {
    let uri = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let cell = |[space, own]: [&str; 2], text: &str| {
        let value = format!(r#"<x:v{space} xmlns:x="{uri}"{own}>{text}</x:v>"#);
        format!(r#"<sheetData><row r="1"><c r="A1" t="str">{value}</c></row></sheetData>"#)
    };
    let merged = |sheet: &str, target| {
        let file = workbook(None, &[("s", "", sheet)]);
        merge(&file, &[target]).content("xl/sheet1.xml")
    };
    let space = r#" xml:space="preserve""#;
    assert_eq!(
        merged(&cell(["", ""], "one"), "a&b"),
        cell(["", ""], "a&amp;b")
    );
    assert_eq!(
        merged(&cell(["", ""], "one"), " a"),
        cell([space, ""], " a")
    );
    assert_eq!(
        merged(&cell(["", space], "one"), " a"),
        cell(["", space], " a")
    );
    let default = r#" xml:space="default""#;
    let sheet = cell(["", default], "one");
    assert_eq!(merged(&sheet, " a"), cell(["", space], " a"));
}

#[test]
fn a_cell_can_have_a_string_of_its_own() {
    let cell = |text: &str| {
        let cells = format!(
            "<c r=\"A1\" t=\"inlineStr\"><is>{text}</is></c><c r=\"B1\"><f>LEN(A1)</f><v>3</v></c>"
        );
        format!("<sheetData><row r=\"1\">{cells}</row></sheetData>")
    };
    let sheet = cell("<t>one</t>");
    let file = workbook(None, &[("s", "", &sheet)]);
    assert!(merge(&file, &["one"]).file == file);
    let merged = merge(&file, &[" a & b"]);
    let expected = cell("<t xml:space=\"preserve\"> a &amp; b</t>");
    assert_eq!(merged.content("xl/sheet1.xml"), expected);
    // The result of the formula is that of the old text.
    let workbook = merged.content(WORKBOOK);
    let expected = "</sheets><calcPr fullCalcOnLoad=\"1\"/>";
    assert!(workbook.ends_with(expected), "{workbook}");
}

#[test]
fn comments_charts_and_properties_are_merged() {
    let comments = |texts: [&str; 2]| {
        format!(
            "<comments{NAMESPACES}><comment><text><r><t>{}</t></r></text></comment><comment><text><t>{}</t></text></comment></comments>",
            texts[0], texts[1]
        )
    };
    let chart = |text: &str| format!("<c{NAMESPACES}><a:p><a:r><a:t>{text}</a:t></a:r></a:p></c>");
    let properties = |text: &str| {
        format!("<p xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{text}</dc:title></p>")
    };
    let (old_comments, old_chart) = (comments(["one", "two"]), chart("title"));
    let old_properties = properties("<![CDATA[a<]]>b");
    let parts = [
        (
            "xl/comments1.xml",
            &*format!("{EXCEL}.comments+xml"),
            &*old_comments,
        ),
        ("xl/chart1.xml", CHART, &old_chart),
        (
            "docProps/core.xml",
            "application/vnd.openxmlformats-package.core-properties+xml",
            &old_properties,
        ),
    ];
    let file = workbook_with(None, &[("s", "", "")], &parts, &[]);
    let mut order = Vec::new();
    let package = Package::new(&file).unwrap();
    ExcelFilter::new()
        .extract(&package, &mut |event| {
            if let PartEvent::TextUnit(unit) = event {
                order.push(unit.source.text.to_string());
            }
        })
        .unwrap();
    let targets: Vec<&str> = order
        .iter()
        .map(|text| match &**text {
            "one" => "jeden",
            "two" => "dwa",
            "title" => "tytuł",
            "a<" => "c<",
            "b" => "d",
            other => panic!("{other}"),
        })
        .collect();
    let merged = merge(&file, &targets);
    assert_eq!(merged.part("xl/comments1.xml"), comments(["jeden", "dwa"]));
    assert_eq!(merged.part("xl/chart1.xml"), chart("tytuł"));
    let expected = properties("<![CDATA[c<]]>d");
    assert_eq!(merged.part("docProps/core.xml"), expected);
}

/// A table in A1:B3 with a row for totals.
fn table(columns: [&str; 2], total: &str, formula: &str) -> String {
    format!(
        concat!(
            r#"<table{} id="4" name="t" displayName="Sales" ref="A1:B3" totalsRowCount="1">"#,
            r#"<autoFilter ref="A1:B2"/><tableColumns count="2">"#,
            r#"<tableColumn id="1" name="{}" totalsRowLabel="{}"/><tableColumn id="2" name="{}">"#,
            "<calculatedColumnFormula>{}</calculatedColumnFormula></tableColumn>",
            "</tableColumns></table>"
        ),
        NAMESPACES, columns[0], total, columns[1], formula
    )
}

/// A workbook with a table, and formulas and buttons that use it.
pub fn workbook_with_table(strings: [&str; 3], formulas: [&str; 3]) -> Vec<u8> {
    let strings = strings.map(|text| format!("<si><t>{text}</t></si>"));
    let sheet = sheet_with_table(formulas[0]);
    let names = format!(
        "<definedNames><definedName name=\"n\">{}</definedName></definedNames><calcPr calcId=\"1\"/>",
        formulas[1]
    );
    let table = table(["Price", "Unit"], "Total", formulas[2]);
    let parts = [
        ("xl/table1.xml", &*format!("{EXCEL}.table+xml"), &*table),
        (WORKBOOK, "", &names),
        (
            "xl/slicer1.xml",
            "application/vnd.ms-excel.slicerCache+xml",
            r#"<slicerCacheDefinition name="Price" sourceName="Price"><tableSlicerCache tableId="4" column="1"/></slicerCacheDefinition>"#,
        ),
    ];
    let relationships = [("xl/sheet1.xml", "table", "table1.xml")];
    workbook_with(
        Some(&strings.concat()),
        &[("s", "", &sheet)],
        &parts,
        &relationships,
    )
}

/// The formula is also in rules for the cells, once in an extension.
fn sheet_with_table(formula: &str) -> String {
    let mut rows = [
        row(1, "", &[("A", 0), ("B", 1)]),
        row(2, "", &[]),
        row(3, "", &[("A", 2)]),
    ];
    rows[1] = rows[1].replace(
        "</row>",
        &format!("<c r=\"B2\"><f>{formula}</f><v>1</v></c></row>"),
    );
    let rules = "<conditionalFormatting><cfRule><formula>?</formula></cfRule></conditionalFormatting>\
        <dataValidations><dataValidation><formula1>?</formula1></dataValidation></dataValidations>\
        <extLst><ext><formula1><f>?</f></formula1></ext></extLst>";
    // A formula with other markup stays there.
    let formula = if ["CDATA", "lt;"].iter().any(|text| formula.contains(text)) {
        "1"
    } else {
        formula
    };
    data(&rows) + &rules.replace('?', formula)
}

#[test]
fn names_of_columns_change_with_their_headers() {
    let old = [
        "Sales&#91;Price]",
        "Sales[[#All],[Unit]]",
        "[Price]&amp;\"[Price]\"",
    ];
    let file = workbook_with_table(["Price", "Unit", "Total"], old);
    assert!(merge(&file, &["Price", "Unit", "Total"]).file == file);

    let merged = merge(&file, &["Cena [zł]", "Unit", "Razem"]);
    assert_eq!(merged.issues, []);
    let expected = table(
        ["Cena [zł]", "Unit"],
        "Razem",
        "[[Cena '[zł']]]&amp;\"[Price]\"",
    );
    assert_eq!(merged.part("xl/table1.xml"), expected);
    let expected = sheet_with_table("Sales[[Cena '[zł']]]");
    assert_eq!(merged.content("xl/sheet1.xml"), expected);
    let workbook = merged.content(WORKBOOK);
    let expected = concat!(
        "<definedNames><definedName name=\"n\">Sales[[#All],[Unit]]</definedName></definedNames>",
        "<calcPr fullCalcOnLoad=\"1\" calcId=\"1\"/>"
    );
    assert!(workbook.ends_with(expected), "{workbook}");
    let slicer = merged.part("xl/slicer1.xml");
    assert!(slicer.contains("name=\"Price\" sourceName=\"Cena [zł]\""));
}

#[test]
fn columns_have_different_names() {
    let formulas = ["Sales[Unit]", "1", "1"];
    let file = workbook_with_table(["Price", "Unit", "Total"], formulas);
    let merged = merge(&file, &["Cena", "CENA", "Total"]);
    assert_eq!(merged.issues, [IssueKind::NumberAdded]);
    let expected = "<si><t>Cena</t></si><si><t>CENA2</t></si><si><t>Total</t></si>";
    assert_eq!(merged.content(SHARED), expected);
    assert_eq!(
        merged.part("xl/table1.xml"),
        table(["Cena", "CENA2"], "Total", "1")
    );
    let expected = sheet_with_table("Sales[CENA2]");
    assert_eq!(merged.content("xl/sheet1.xml"), expected);

    let formulas = ["<![CDATA[Sales[Price]&\"<\"]]>", "1", "1"];
    let file = workbook_with_table(["Price", "Unit", "Total"], formulas);
    let merged = merge(&file, &["Cena", "Unit", "Total"]);
    let expected = sheet_with_table("Sales[Cena]&amp;\"&lt;\"");
    assert_eq!(merged.content("xl/sheet1.xml"), expected);

    // XML cannot have some characters, which then make no difference.
    let merged = merge(&file, &["Cena", "Cena\u{1}", "Total"]);
    let issues = [IssueKind::NumberAdded, IssueKind::LostCharacters];
    assert_eq!(merged.issues, issues);
    let xml = merged.part("xl/table1.xml");
    assert_eq!(xml, table(["Cena", "Cena2"], "Total", "1"));
    assert!(merged.content(SHARED).contains("<si><t>Cena2</t></si>"));

    // Excel does not open a table with a column that has no name, or a long one.
    for target in ["", " ", "\u{ffff}", &"x".repeat(251)] {
        let merged = merge(&file, &[target, "Unit", "Total"]);
        assert_eq!(merged.issues.last(), Some(&IssueKind::NotWritten));
        assert!(merged.file == file);
    }
}

#[test]
fn fields_of_pivot_tables_change_with_their_headers() {
    let strings = ["Price", "Unit", "Sum of Price", "Other"];
    let strings = strings.map(|text| format!("<si><t>{text}</t></si>"));
    let source = data(&[row(1, "", &[("A", 0), ("B", 1)])]);
    let pivot_sheet = |formula: &str| {
        let formula = format!("<c r=\"C9\"><f>{formula}</f><v>1</v></c></row>");
        let formula = row(9, "", &[]).replace("</row>", &formula);
        data(&[row(3, "", &[("A", 2), ("B", 1)]), formula])
    };
    let cache = |name: &str| {
        format!(
            concat!(
                "<pivotCacheDefinition{}><cacheSource type=\"worksheet\">",
                "<worksheetSource ref=\"A1:B5\" sheet=\"in\"/></cacheSource><cacheFields>",
                "<cacheField name=\"{}\"/><cacheField name=\"Unit\"/>",
                "</cacheFields></pivotCacheDefinition>"
            ),
            NAMESPACES, name
        )
    };
    let pivot = |name: &str| {
        format!(
            concat!(
                "<pivotTableDefinition{} name=\"p\"><location ref=\"A3:B6\"/>",
                "<dataFields><dataField name=\"{}\" fld=\"0\"/></dataFields></pivotTableDefinition>"
            ),
            NAMESPACES, name
        )
    };
    let (old_cache, old_pivot) = (cache("Price"), pivot("Sum of Price"));
    // Another worksheet has a pivot table with the same name.
    let other_pivot = pivot("Other").replace("A3:B6", "A1:A1");
    let slicer = |field: &str| {
        format!(
            "<slicerCacheDefinition sourceName=\"{field}\"><pivotTable tabId=\"2\" name=\"P\"/></slicerCacheDefinition>"
        )
    };
    let old_slicer = slicer("Price");
    let names = |formula: &str| {
        format!(
            "<definedNames><definedName name=\"n\" localSheetId=\" 1 \">{formula}</definedName></definedNames>"
        )
    };
    let parts = [
        (WORKBOOK, "", &*names("GETPIVOTDATA(\"Price\",$A$3)")),
        (
            "xl/slicer1.xml",
            "application/vnd.ms-excel.slicerCache+xml",
            &old_slicer,
        ),
        (
            "xl/pivot2.xml",
            &*format!("{EXCEL}.pivotTable+xml"),
            &other_pivot,
        ),
        (
            "xl/cache1.xml",
            &*format!("{EXCEL}.pivotCacheDefinition+xml"),
            &*old_cache,
        ),
        (
            "xl/pivot1.xml",
            &*format!("{EXCEL}.pivotTable+xml"),
            &old_pivot,
        ),
    ];
    let relationships = [
        ("xl/sheet1.xml", "pivotTable", "pivot2.xml"),
        ("xl/sheet2.xml", "pivotTable", "pivot1.xml"),
        ("xl/pivot1.xml", "pivotCacheDefinition", "cache1.xml"),
    ];
    let formula = "GETPIVOTDATA(\"Sum of Price\",$A$3,\"Price\",1)";
    let sheets = [("in", "", &*source), ("out", "", &pivot_sheet(formula))];
    let file = workbook_with(Some(&strings.concat()), &sheets, &parts, &relationships);
    let merged = merge(&file, &["Cena", "Unit", "Suma", "Unit"]);
    assert_eq!(merged.issues, []);
    assert_eq!(merged.part("xl/cache1.xml"), cache("Cena"));
    assert_eq!(merged.part("xl/pivot1.xml"), pivot("Suma"));
    let expected = pivot_sheet("GETPIVOTDATA(\"Suma\",$A$3,\"Cena\",1)");
    assert_eq!(merged.content("xl/sheet2.xml"), expected);
    assert_eq!(merged.part("xl/slicer1.xml"), slicer("Cena"));
    let workbook = merged.content(WORKBOOK);
    let expected = names("GETPIVOTDATA(\"Cena\",$A$3)");
    assert!(
        workbook.contains(&expected[..expected.len() - 15]),
        "{workbook}"
    );
}

#[test]
fn worksheets_have_the_direction_of_the_language() {
    let sheet = |views: &str| format!("<sheetPr/>{views}{}", data(&[row(1, "", &[("A", 0)])]));
    let styles = |order: [u32; 2]| {
        let [first, second] = order;
        format!(
            "<styleSheet{NAMESPACES}><xf><alignment readingOrder=\"{first}\"/></xf><xf><alignment readingOrder=\"{second}\"/></xf></styleSheet>"
        )
    };
    let old = styles([0, 1]);
    let parts = [("xl/styles.xml", &*format!("{EXCEL}.styles+xml"), &*old)];
    let views = "<sheetViews><sheetView workbookViewId=\"0\"/></sheetViews>";
    let sheets = [
        ("a", "", &*sheet(views)),
        ("b", "", &sheet("")),
        ("c", "", &sheet("<sheetViews />")),
        ("d", "", &sheet("<sheetViews><extLst/></sheetViews>")),
    ];
    let file = workbook_with(Some(STRINGS), &sheets, &parts, &[]);
    let merged = merge_to("ar", &file, &["צ"; 4]);
    let new_views = views.replace(" workbook", " rightToLeft=\"1\" workbook");
    assert_eq!(merged.content("xl/sheet1.xml"), sheet(&new_views));
    let new_views = "<sheetViews><sheetView rightToLeft=\"1\" workbookViewId=\"0\"/></sheetViews>";
    assert_eq!(merged.content("xl/sheet2.xml"), sheet(new_views));
    assert_eq!(merged.content("xl/sheet3.xml"), sheet(new_views));
    let new_views = new_views.replace("</sheetViews>", "<extLst/></sheetViews>");
    assert_eq!(merged.content("xl/sheet4.xml"), sheet(&new_views));
    assert_eq!(merged.part("xl/styles.xml"), styles([0, 2]));
}

#[test]
fn charts_can_follow_the_standard_strictly() {
    let chart = |paragraph: &str| {
        let namespace = "http://purl.oclc.org/ooxml/drawingml/main";
        format!("<c xmlns:a=\"{namespace}\">{paragraph}</c>")
    };
    let old = chart("<a:p><a:r><a:rPr lang=\"en-US\"/><a:t>one</a:t></a:r></a:p>");
    let parts = [("xl/chart1.xml", CHART, &*old)];
    let file = workbook_with(None, &[("s", "", "")], &parts, &[]);
    let merged = merge(&file, &[" a\nb"]);
    let format = "<a:rPr lang=\"pl\"/>";
    let expected = chart(&format!(
        "<a:p><a:r>{format}<a:t> a</a:t></a:r><a:br>{format}</a:br><a:r>{format}<a:t>b</a:t></a:r></a:p>"
    ));
    assert_eq!(merged.part("xl/chart1.xml"), expected);
}
