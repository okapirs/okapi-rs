//! The texts of Word documents. The whole of a document is checked against Tikal in
//! `okapi-cli`.

use okapi_openxml::{Package, PackageError, PartEvent, WordFilter};

mod common;
#[path = "common/fragments.rs"]
mod fragments;

use fragments::show;

const NAMESPACES: &str = concat!(
    r#" xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#,
    r#" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#,
);

const WORD: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

/// A document with a body, styles and properties.
fn document(body: &str, styles: &str, properties: &str) -> Vec<u8> {
    document_with(body, styles, properties, &[], "")
}

/// A document with more parts: their paths, content types and XML. `relationships` are
/// more of those of the main part.
fn document_with(
    body: &str,
    styles: &str,
    properties: &str,
    parts: &[(&str, &str, &str)],
    relationships: &str,
) -> Vec<u8> {
    let types = [
        ("word/document.xml", &*format!("{WORD}.document.main+xml")),
        ("word/styles.xml", &format!("{WORD}.styles+xml")),
        (
            "docProps/core.xml",
            "application/vnd.openxmlformats-package.core-properties+xml",
        ),
    ];
    let more_types = parts
        .iter()
        .map(|&(part, content_type, _)| (part, content_type));
    let types = types.into_iter().chain(more_types);
    let types = types.map(|(part, content_type)| {
        format!(r#"<Override PartName="/{part}" ContentType="{content_type}"/>"#)
    });
    let relationship = |kind: &str, target: &str, more: &str| {
        format!(
            concat!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                r#"<Relationship Id="r1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{}" Target="{}"/>"#,
                r#"{}</Relationships>"#
            ),
            kind, target, more
        )
    };
    let files = [
        (
            "[Content_Types].xml",
            format!(
                concat!(
                    r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
                    r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
                    "{}</Types>"
                ),
                types.collect::<String>()
            ),
        ),
        (
            "_rels/.rels",
            relationship("officeDocument", "word/document.xml", ""),
        ),
        (
            "word/document.xml",
            format!("<w:document{NAMESPACES}><w:body>{body}</w:body></w:document>"),
        ),
        (
            "word/_rels/document.xml.rels",
            relationship("styles", "styles.xml", relationships),
        ),
        (
            "word/styles.xml",
            format!("<w:styles{NAMESPACES}>{styles}</w:styles>"),
        ),
        (
            "docProps/core.xml",
            format!(r#"<cp:p xmlns:cp="urn:cp" xmlns:dc="urn:dc">{properties}</cp:p>"#),
        ),
    ];
    let more = parts.iter().map(|&(name, _, content)| (name, content));
    let files = files.iter().map(|(name, content)| (*name, &**content));
    let files: Vec<_> = files.chain(more).collect();
    common::zip(&files, common::Style::default())
}

/// The identifiers and the texts of all units.
fn units(file: &[u8]) -> Result<Vec<(String, String)>, PackageError> {
    units_with(&WordFilter::new("en"), file)
}

fn units_with(filter: &WordFilter, file: &[u8]) -> Result<Vec<(String, String)>, PackageError> {
    let package = Package::new(file)?;
    let mut units = Vec::new();
    filter.extract(&package, &mut |event| {
        if let PartEvent::TextUnit(unit) = event {
            units.push((unit.id.to_string(), show(&unit.source)));
        }
    })?;
    Ok(units)
}

#[track_caller]
fn assert_texts(body: &str, styles: &str, expected: &[&str]) {
    let units = units(&document(body, styles, "")).unwrap();
    let texts: Vec<_> = units.iter().map(|(_, text)| text).collect();
    assert_eq!(texts, expected);
}

fn run(properties: &str, text: &str) -> String {
    format!("<w:r><w:rPr>{properties}</w:rPr><w:t>{text}</w:t></w:r>")
}

fn paragraph(runs: &[String]) -> String {
    format!("<w:p>{}</w:p>", runs.concat())
}

#[test]
fn text_that_looks_the_same_needs_no_codes() {
    let runs = [run("", "o"), run("", "ka"), run("<w:lang/>", "pi")];
    assert_texts(&paragraph(&runs), "", &["okapi"]);
    let bold = [run("<w:b/>", "o"), run("<w:b/><w:noProof/>", "kapi")];
    assert_texts(&paragraph(&bold), "", &["okapi"]);
}

#[test]
fn other_formatting_becomes_codes() {
    let runs = [run("", "an "), run("<w:b/>", "okapi"), run("", "!")];
    assert_texts(&paragraph(&runs), "", &["an [1]okapi[/1]!"]);
}

#[test]
fn colors_have_names() {
    let runs = [
        run(r#"<w:color w:val="red"/>"#, "o"),
        run(r#"<w:color w:val="FF0000"/>"#, "ka"),
        run(r#"<w:color w:val="00FF00"/>"#, "pi"),
    ];
    assert_texts(&paragraph(&runs), "", &["oka[1]pi[/1]"]);
}

#[test]
fn formatting_that_the_style_has_already_makes_no_difference() {
    let style = concat!(
        r#"<w:style w:type="paragraph" w:styleId="H"><w:rPr><w:b/></w:rPr></w:style>"#,
        r#"<w:style w:type="character" w:styleId="S"/>"#
    );
    let body = |style: &str| {
        let runs = [run("", "an "), run("<w:b/>", "okapi")].concat();
        format!(r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr>{runs}</w:p>"#)
    };
    assert_texts(&body("H"), style, &["an okapi"]);
    assert_texts(&body("S"), style, &["an [1]okapi[/1]"]);
}

#[test]
fn a_paragraph_whose_end_is_deleted_goes_on() {
    let start = r#"<w:p><w:pPr><w:rPr><w:del w:id="1"/></w:rPr></w:pPr>"#;
    let body = format!(
        "{start}{}</w:p>{}",
        run("", "an "),
        paragraph(&[run("", "okapi")])
    );
    assert_texts(&body, "", &["an okapi"]);
}

/// Here the deleted end is part of what the formatting was before a change.
#[test]
fn an_end_that_is_not_deleted_any_more_counts() {
    for change in [
        r#"<w:rPrChange><w:rPr><w:del w:id="1"/></w:rPr></w:rPrChange>"#,
        r#"<w:ins w:id="1"><w:del w:id="2"/></w:ins>"#,
    ] {
        let body = format!(
            "<w:p><w:pPr><w:rPr>{change}</w:rPr></w:pPr>{}</w:p>{}",
            run("", "an"),
            paragraph(&[run("", "okapi")])
        );
        assert_texts(&body, "", &["an", "okapi"]);
    }
}

#[test]
fn joined_paragraphs_have_the_span_of_all() {
    let start = r#"<w:p><w:pPr><w:rPr><w:del w:id="1"/></w:rPr></w:pPr>"#;
    let (one, two) = (run("", "1"), paragraph(&[run("", "2")]));
    let body = format!("{start}{one}</w:p>{start}</w:p>{two}");
    let file = document(&body, "", "");
    let package = Package::new(&file).unwrap();
    let xml = package.read("word/document.xml").unwrap().text;
    let mut spans = Vec::new();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            spans.push(xml[unit.span].to_owned());
        }
    };
    WordFilter::new("en").extract(&package, &mut sink).unwrap();
    assert_eq!(spans, [body]);
}

const FIELD_CODE: &str = "<w:r><w:instrText>HYPERLINK x</w:instrText></w:r>";

fn field(mark: &str) -> String {
    format!(r#"<w:r><w:fldChar w:fldCharType="{mark}"/></w:r>"#)
}

#[test]
fn a_field_can_go_on_in_other_paragraphs() {
    let link = [field("begin"), FIELD_CODE.to_owned(), field("separate")].concat();
    let body = [
        paragraph(&[run("", "one "), link, run("", "two")]),
        paragraph(&[run("", "three")]),
        paragraph(&[run("", "four"), field("end"), run("", " five")]),
        paragraph(&[run("", "six")]),
    ];
    let expected = ["one [1/]two[2/]three[3/]four[4/] five", "six"];
    assert_texts(&body.concat(), "", &expected);
}

fn row(properties: &str, content: &str) -> String {
    format!("<w:tr><w:trPr>{properties}</w:trPr><w:tc>{content}</w:tc></w:tr>")
}

#[test]
fn deleted_rows_have_no_text() {
    let cell = |text: &str| paragraph(&[run("", text)]);
    let rows = [
        row("", &cell("one")),
        row(r#"<w:del w:id="1"/>"#, &cell("two")),
        row("", &cell("three")),
    ];
    let body = format!("<w:tbl>{}</w:tbl>", rows.concat());
    assert_texts(&body, "", &["one", "three"]);
}

#[test]
fn text_that_was_moved_away_is_left_out() {
    let start = r#"<w:moveFromRangeStart w:id="1" w:name="m"/>"#.to_owned();
    let end = r#"<w:moveFromRangeEnd w:id="1"/>"#.to_owned();
    let rows = [
        row("", &paragraph(&[run("", "one")])),
        row("", &paragraph(&[start, run("", "two")])),
        row("", &paragraph(&[run("", "x"), end, run("", "three")])),
        row("", &paragraph(&[run("", "four")])),
    ];
    let body = format!("<w:tbl>{}</w:tbl>", rows.concat());
    assert_texts(&body, "", &["one", "three", "four"]);
}

#[test]
fn hidden_text_stays_hidden_after_more_formatting() {
    let hidden = "<w:r><w:rPr><w:vanish/></w:rPr><w:rPr><w:b/></w:rPr><w:t>no</w:t></w:r>";
    let runs = [hidden.to_owned(), run("", "okapi")];
    assert_texts(&paragraph(&runs), "", &["[1/]okapi"]);
}

const CHARACTER: &str = r#"<w:style w:type="character" w:styleId"#;

#[test]
fn styles_are_based_on_others_and_linked() {
    let styles = [
        r#"<w:style w:type="paragraph" w:styleId="H"><w:link w:val="L"/></w:style>"#,
        &format!(r#"{CHARACTER}="L"><w:rPr><w:b/></w:rPr></w:style>"#),
        &format!(r#"{CHARACTER}="C"><w:basedOn w:val="B"/></w:style>"#),
        &format!(r#"{CHARACTER}="B"><w:rPr><w:i/></w:rPr></w:style>"#),
    ];
    let runs = [
        run("<w:b/>", "a"),
        run(r#"<w:rStyle w:val="C"/><w:b/>"#, "b"),
        run(r#"<w:rStyle w:val="C"/><w:i/>"#, "c"),
    ];
    let body = format!(
        r#"<w:p><w:pPr><w:pStyle w:val="H"/></w:pPr>{}</w:p>"#,
        runs.concat()
    );
    assert_texts(&body, &styles.concat(), &["a[1]bc[/1]"]);
}

/// Okapi never comes to an end with these.
#[test]
fn styles_can_be_based_on_each_other() {
    let styles = [
        format!(r#"{CHARACTER}="A"><w:basedOn w:val="B"/><w:rPr><w:b/></w:rPr></w:style>"#),
        format!(r#"{CHARACTER}="B"><w:basedOn w:val="A"/><w:rPr><w:i/></w:rPr></w:style>"#),
    ];
    let runs = [
        run(r#"<w:rStyle w:val="A"/>"#, "a"),
        run(r#"<w:rStyle w:val="A"/><w:b/><w:i/>"#, "b"),
    ];
    assert_texts(&paragraph(&runs), &styles.concat(), &["ab"]);
}

#[test]
fn only_defaults_that_come_first_count() {
    let defaults = |properties: &str| {
        let properties = format!("<w:rPrDefault><w:rPr>{properties}</w:rPr></w:rPrDefault>");
        format!("<w:docDefaults>{properties}</w:docDefaults>")
    };
    let (bold, italic) = (defaults("<w:b/>"), defaults("<w:i/>"));
    let body = paragraph(&[run("", "a"), run("<w:b/>", "b")]);
    assert_texts(&body, &bold, &["ab"]);
    assert_texts(&body, &[&*bold, &italic].concat(), &["ab"]);
    assert_texts(
        &body,
        &["<w:latentStyles/>", &bold].concat(),
        &["a[1]b[/1]"],
    );
}

#[test]
fn a_glossary_has_styles_of_its_own_if_the_document_mentions_it() {
    let bold = run("<w:b/>", "b");
    let body = paragraph(&[run("", "a"), bold]);
    let glossary = format!("<w:glossaryDocument{NAMESPACES}>{body}</w:glossaryDocument>");
    let relationship = |kind: &str, target: &str| {
        format!(
            r#"<Relationship Id="r2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/>"#
        )
    };
    let styles = concat!(
        "<w:docDefaults><w:rPrDefault><w:rPr><w:b/></w:rPr></w:rPrDefault></w:docDefaults>",
        "</w:styles>"
    );
    let parts = [
        (
            "word/glossary/document.xml",
            &*format!("{WORD}.document.glossary+xml"),
            &*glossary,
        ),
        (
            "word/glossary/styles.xml",
            &format!("{WORD}.styles+xml"),
            &format!("<w:styles{NAMESPACES}>{styles}"),
        ),
        (
            "word/glossary/_rels/document.xml.rels",
            "application/vnd.openxmlformats-package.relationships+xml",
            &format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#,
                relationship("styles", "styles.xml")
            ),
        ),
    ];
    let link = relationship("glossaryDocument", "glossary/document.xml");
    for (link, expected) in [(&*link, "ab"), ("", "a[1]b[/1]")] {
        let units = units(&document_with("", "", "", &parts, link)).unwrap();
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].1, expected);
    }
}

#[test]
fn charts_and_diagrams_have_texts() {
    let office = "application/vnd.openxmlformats-officedocument.drawingml";
    let chart = concat!(
        r#"<a:p><a:r><a:rPr b="1"/><a:t>two</a:t></a:r>"#,
        r#"<a:r><a:rPr/><a:t> three</a:t></a:r></a:p>"#
    );
    // Okapi does not count a no-break space as whitespace.
    let diagram = concat!(
        r#"<a:nvPicPr><a:cNvPr name=" "/><a:cNvPr name="&#xA0;"/></a:nvPicPr>"#,
        r#"<p:nvPicPr xmlns:p="urn:p"><p:cNvPr name="hidden" hidden="1"/>"#,
        r#"<p:cNvPr name="shown" hidden="0"/></p:nvPicPr>"#
    );
    let parts = [
        (
            "word/charts/chart1.xml",
            &*format!("{office}.chart+xml"),
            &*format!("<c{NAMESPACES}>{chart}</c>"),
        ),
        (
            "word/diagrams/data1.xml",
            &format!("{office}.diagramData+xml"),
            &format!("<d{NAMESPACES}>{diagram}</d>"),
        ),
    ];
    let units = units(&document_with("", "", "", &parts, "")).unwrap();
    let texts: Vec<_> = units.iter().map(|(_, text)| text).collect();
    assert_eq!(texts, ["[1]two[/1] three", "\u{A0}", "shown"]);
}

#[test]
fn quotation_marks_have_east_asian_fonts_in_some_languages() {
    let quote = |font: &str| {
        let fonts = format!(r#"<w:rFonts w:hAnsi="A" w:eastAsia="{font}"/>"#);
        run(&fonts, "\u{201C}")
    };
    let file = document(&paragraph(&[quote("B"), quote("C")]), "", "");
    let codes = |language: &str| {
        let mut codes = 0;
        let mut sink = |event: PartEvent<'_>| {
            if let PartEvent::TextUnit(unit) = event {
                codes += unit.source.codes.len();
            }
        };
        let package = Package::new(&file).unwrap();
        let filter = WordFilter::new(language);
        filter.extract(&package, &mut sink).unwrap();
        codes
    };
    assert_eq!(["en", "ja", "ja-JP", "JA_jp"].map(codes), [0, 0, 2, 2]);
}

#[test]
fn text_in_a_drawing_has_formatting_of_its_own() {
    let body = concat!(
        r#"<w:p><w:pPr><w:rPr><w:del/></w:rPr></w:pPr><w:r><w:br/></w:r></w:p>"#,
        r#"<a:p><a:r><a:t>okapi</a:t></a:r></a:p>"#
    );
    assert_texts(body, "", &["[1]okapi[/1]"]);
}

#[test]
fn characters_that_okapi_uses_for_codes_are_text() {
    let text = "an \u{E101}\u{E110}okapi";
    assert_texts(&paragraph(&[run("", text)]), "", &[text]);
}

#[test]
fn units_are_numbered_in_their_part() {
    let body = [paragraph(&[run("", "one")]), paragraph(&[run("", "two")])].concat();
    let properties = "<dc:title>three</dc:title><dc:language>en</dc:language>";
    let expected = [
        ("NFDBB2FA9-tu1", "one"),
        ("NFDBB2FA9-tu2", "two"),
        ("tu1", "three"),
    ];
    assert_eq!(
        units(&document(&body, "", properties)).unwrap(),
        expected.map(|(id, text)| (id.to_owned(), text.to_owned()))
    );
}

/// Okapi takes an empty element for one that starts and never ends.
#[test]
fn empty_properties_can_be_units() {
    let properties = |properties: &str| {
        let units = units(&document("", "", properties)).unwrap().into_iter();
        let units = units.map(|(id, text)| format!("{id}: {text}"));
        units.collect::<Vec<_>>()
    };
    assert_eq!(properties("<dc:title></dc:title>"), [""; 0]);
    assert_eq!(
        properties("<dc:title/><dc:subject/><dc:creator>x</dc:creator>"),
        ["tu3: x"]
    );
    assert_eq!(
        properties("<dc:title/><cp:lastModifiedBy>x</cp:lastModifiedBy>"),
        ["tu1: "]
    );
    assert_eq!(
        properties("<dc:title>x</dc:title><cp:keywords/><cp:category/>"),
        ["tu1: x", "tu2: "]
    );
}

#[test]
fn cdata_sections_are_units_of_their_own() {
    let properties = |properties: &str| {
        let units = units(&document("", "", properties)).unwrap().into_iter();
        let units = units.map(|(id, text)| format!("{id}: {text}"));
        units.collect::<Vec<_>>()
    };
    assert_eq!(
        properties("<dc:title>a<![CDATA[<b>]]>c</dc:title>"),
        ["tu2: <b>", "tu1: ac"]
    );
    for inside in ["", "<cp:lastModifiedBy/>"] {
        let excluded = format!("<cp:lastModifiedBy>{inside}<![CDATA[a]]></cp:lastModifiedBy>");
        assert_eq!(
            properties(&format!("{excluded}<dc:title>b</dc:title>")),
            ["tu1: b"]
        );
    }
}

#[test]
fn line_ends_in_properties_are_line_feeds() {
    let file = document("", "", "<dc:title>a&#13;b&#13;&#10;c</dc:title>");
    assert_eq!(units(&file).unwrap()[0].1, "a\nb\nc");
}

#[test]
fn slashes_in_names_are_errors() {
    let text = paragraph(&[run("", "a")]);
    let underlined = paragraph(&[run("<w:u//>", "a")]);
    let style = r#"<w:style w:styleId="a"><w:rPr><w:u//></w:rPr></w:style>"#;
    for (body, styles, properties) in [
        ("<xmlns//>", "", ""),
        (&underlined, "", ""),
        (&text, "<xmlns//>", ""),
        (&text, style, ""),
        (&text, "", "<xmlns//>"),
        (&text, "", "<dc:title//>"),
    ] {
        let error = units(&document(body, styles, properties)).unwrap_err();
        assert!(error.to_string().contains("slash"), "{error}");
    }
}

/// Small files that took minutes or all of the memory.
#[test]
fn hostile_documents_are_quick() {
    let extract = |body: &str, styles: &str| units(&document(body, styles, ""));
    let error = |body: &str, styles: &str| extract(body, styles).unwrap_err().to_string();
    let text = paragraph(&[run("", "a")]);

    let prefixes = |count: usize| {
        let declare = |i| format!(r#" xmlns:p{i}="urn:{i}""#);
        (0..count).map(declare).collect::<String>()
    };
    let paragraphs = r#"<w:p xmlns:z="urn:z"/>"#.repeat(20_000);
    let body = format!("<w:x{}>{paragraphs}{text}</w:x>", prefixes(900));
    assert_eq!(extract(&body, "").unwrap().len(), 1);
    let message = error(&format!("<w:x{}/>", prefixes(2_000)), "");
    assert!(message.contains("attributes"), "{message}");
    let open = |i| format!(r#"<w:sdt xmlns:p{i}="urn:{i}">"#);
    let nested: String = (0..20_000).map(open).collect();
    let body = format!("{nested}{text}{}", "</w:sdt>".repeat(20_000));
    assert_eq!(extract(&body, "").unwrap().len(), 1);

    let deleted = r#"<w:p><w:pPr><w:rPr><w:del/></w:rPr></w:pPr><w:r><w:t>a</w:t></w:r></w:p>"#;
    let units = extract(&deleted.repeat(20_000), "").unwrap();
    assert_eq!(units.len(), 1);

    let styles = |property: fn(usize) -> String, count: usize| {
        let style = |i: usize| {
            let start = format!(r#"<w:style w:type="paragraph" w:styleId="S{i}">"#);
            let parent = format!(r#"<w:basedOn w:val="S{}"/>"#, i.wrapping_sub(1));
            format!("{start}{parent}<w:rPr>{}</w:rPr></w:style>", property(i))
        };
        (0..count).map(style).collect::<String>()
    };
    let styled = |i| {
        let style = format!(r#"<w:pPr><w:pStyle w:val="S{i}"/></w:pPr>"#);
        format!("<w:p>{style}{}</w:p>", run("", "a"))
    };
    let body: String = (0..2_000).map(styled).collect();
    let units = extract(&body, &styles(|_| "<w:b/>".to_owned(), 2_000)).unwrap();
    assert_eq!(units.len(), 2_000);
    let message = error(&body, &styles(|i| format!("<w:u{i}/>"), 2_000));
    assert!(message.contains("properties"), "{message}");
    let properties: String = (0..20_000).map(|i| format!("<w:u{i}/>")).collect();
    let message = error(&paragraph(&[run(&properties, "a")]), "");
    assert!(message.contains("properties"), "{message}");
}

#[test]
fn errors_name_the_part_and_the_place() {
    let error = |body: &str| units(&document(body, "", "")).unwrap_err().to_string();
    let message = error("<w:p>\n<w:r></w:p>");
    assert!(
        message.starts_with("word/document.xml: line 2, column "),
        "{message}"
    );
    let message = error("<x:p/>");
    assert!(message.contains("word/document.xml: line 1"), "{message}");
}

#[test]
fn a_document_that_is_too_deep_is_an_error() {
    let deep = |levels: usize| {
        let (start, end) = ("<w:p><w:r><w:pict>", "</w:pict></w:r></w:p>");
        let body = [&start.repeat(levels), "", &end.repeat(levels)].concat();
        units(&document(&body, "", ""))
    };
    assert_eq!(deep(100).unwrap(), []);
    let error = deep(10_000).unwrap_err().to_string();
    assert!(error.contains("too deep"), "{error}");
}

#[path = "word/merge.rs"]
mod merge;
#[path = "word/options.rs"]
mod options;
