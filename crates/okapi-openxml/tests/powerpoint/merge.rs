//! Translations in PowerPoint documents.

use okapi_core::{IssueKind, TranslatedUnit, Translations};
use okapi_openxml::{Package, PartEvent, PowerPointFilter};

use super::fragments::fragment;
use super::{
    BOLD, CHART, Deck, NAMESPACES, deck_with_everything, filter, paragraph, run, shape, shape_with,
    texts,
};

struct Merged {
    file: Vec<u8>,
    issues: Vec<IssueKind>,
}

impl Merged {
    fn part(&self, name: &str) -> String {
        Package::new(&self.file).unwrap().read(name).unwrap().text
    }
}

/// Merges `targets` for the first units of a file, from English to `language`.
fn merge(filter: &PowerPointFilter, language: &str, file: &[u8], targets: &[&str]) -> Merged {
    let from = if language == "en" { "he" } else { "en" };
    let mut translations = Translations {
        source_language: Some(from.to_owned()),
        target_language: Some(language.to_owned()),
        ..Translations::default()
    };
    let package = Package::new(file).unwrap();
    let mut targets = targets.iter();
    let mut part = String::new();
    let mut sink = |event: PartEvent<'_>| match event {
        PartEvent::StartPart(name) => part = name.to_owned(),
        PartEvent::TextUnit(unit) => {
            let target = targets.next().map(|target| fragment(target, &unit.source));
            let source = unit.source.into_owned();
            let translated = TranslatedUnit { source, target };
            // Comments and properties have the same identifiers.
            let of_part = translations.repeated.entry(part.clone()).or_default();
            of_part.insert(unit.id.to_string(), translated);
        }
        _ => {}
    };
    filter.extract(&package, &mut sink).unwrap();
    assert_eq!(targets.next(), None);
    let (file, report) = filter.merge(&package, &translations).unwrap();
    let issues = report.issues.into_iter().map(|issue| issue.kind).collect();
    Merged { file, issues }
}

const SLIDE: &str = "ppt/slide1.xml";

#[test]
fn only_paragraphs_that_change_are_written_again() {
    let same = "<a:p  x='1'><a:r><a:t>o</a:t></a:r> <a:r><a:t>k</a:t></a:r></a:p >";
    let text = |text: &str| {
        let runs = [run(BOLD, "", text), run("", "", " b")];
        format!(
            "<a:p><a:pPr lvl='0'/>{}<a:endParaRPr/></a:p>",
            runs.concat()
        )
    };
    let shapes = |middle: &str| shape_with(1, "", "", &[same, &text(middle), same].concat());
    let deck = Deck::new(&[&shapes("a")]);
    let file = deck.file();
    let merged = merge(&filter(&[]), "pl", &file, &["ok", "[1]ą &[/1] b"]);
    assert_eq!(merged.issues, []);
    let before = Package::new(&file).unwrap().read(SLIDE).unwrap().text;
    assert_eq!(
        merged.part(SLIDE),
        before.replace(&text("a"), &text("ą &amp;"))
    );
    assert_eq!(merge(&filter(&[]), "pl", &file, &["ok"]).file, file);
}

#[test]
fn all_kinds_of_parts_can_be_translated() {
    let deck = deck_with_everything();
    let options = ["bExtractExternalHyperlinks.b=true"];
    let filter = filter(&options);
    let targets: Vec<_> = texts(&options, &deck)
        .iter()
        .map(|text| format!("ż{text}"))
        .collect();
    let targets: Vec<_> = targets.iter().map(|target| &**target).collect();
    let merged = merge(&filter, "pl", &deck.file(), &targets);
    assert_eq!(merged.issues, []);
    assert_eq!(super::try_texts(&filter, &merged.file).unwrap(), targets);
}

/// Merges a slide from English to Hebrew, or back, and compares its shapes.
#[track_caller]
fn assert_direction(language: &str, deck: &Deck, from: &str, to: &str) {
    let file = deck.file();
    let before = Package::new(&file).unwrap().read(SLIDE).unwrap().text;
    assert!(before.contains(from), "{before}");
    let merged = merge(&filter(&[]), language, &file, &["x"]);
    assert_eq!(merged.part(SLIDE), before.replace(from, to));
}

#[test]
fn paragraphs_change_their_side_with_the_direction() {
    let text = |properties: &str| {
        let content = format!("{properties}{}", run("", "", "x"));
        shape_with(1, "", "", &paragraph(&content))
    };
    let run = run("", "", "x");
    for (properties, changed) in [
        ("", r#"<a:pPr algn="r" rtl="1"/>"#),
        ("<a:pPr/>", r#"<a:pPr algn="r" rtl="1"/>"#),
        (
            r#"<a:pPr algn="r" lvl="1"/>"#,
            r#"<a:pPr rtl="1" algn="l" lvl="1"/>"#,
        ),
        (r#"<a:pPr algn="ctr"/>"#, r#"<a:pPr rtl="1" algn="ctr"/>"#),
        (r#"<a:pPr rtl="0"/>"#, r#"<a:pPr algn="r" rtl="1"/>"#),
        (r#"<a:pPr rtl="1"/>"#, r#"<a:pPr rtl="1"/>"#),
    ] {
        let deck = Deck::new(&[&text(properties)]);
        let from = format!("<a:p>{properties}{run}");
        assert_direction("he", &deck, &from, &format!("<a:p>{changed}{run}"));
        // The way back gives another way to say the same.
        if properties.contains("algn") {
            let deck = Deck::new(&[&text(changed)]);
            let from = format!("<a:p>{changed}{run}");
            let to = properties.replace("<a:pPr", r#"<a:pPr rtl="0""#);
            assert_direction("en", &deck, &from, &format!("<a:p>{to}{run}"));
        }
    }
}

#[test]
fn empty_paragraphs_change_their_side() {
    let shape = |empty: &str| shape_with(1, "", "", &(paragraph(&run("", "", "x")) + empty));
    let deck = Deck::new(&[&shape("<a:p/>")]);
    let merged = merge(&filter(&[]), "he", &deck.file(), &["x"]);
    let empty = r#"<a:p><a:pPr algn="r" rtl="1"/></a:p>"#;
    assert!(merged.part(SLIDE).contains(empty));
    assert_eq!(merged.part(SLIDE).matches("rtl").count(), 2);
}

#[test]
fn the_side_of_a_paragraph_can_come_from_a_style() {
    let content = run("", "", "x");
    let level = |attributes: &str| format!("<a:lstStyle><a:lvl2pPr{attributes}/></a:lstStyle>");
    let paragraph = format!(r#"<a:p><a:pPr lvl="1"/>{content}</a:p>"#);
    let slide = |style: &str| {
        let kind = r#"<p:ph type="title"/>"#;
        shape_with(1, "", kind, &format!("{style}{paragraph}"))
    };
    let to = |attributes: &str| paragraph.replace("<a:pPr", &format!("<a:pPr {attributes}"));
    let mut deck = Deck::new(&[&slide("")]);
    let styles = level(r#" algn="ctr""#).replace("a:lstStyle", "p:titleStyle");
    deck.add_master("", &format!("<p:txStyles>{styles}</p:txStyles>"));
    assert_direction("he", &deck, &paragraph, &to(r#"rtl="1""#));

    let layout = slide(&level(r#" algn="r""#)).replace(&paragraph, "");
    deck.add_shapes("ppt/layout.xml", "sldLayout", ("", ""), &layout);
    assert_direction("he", &deck, &paragraph, &to(r#"algn="l" rtl="1""#));

    let layout = slide(&level(r#" algn="r" rtl="1""#)).replace(&paragraph, "");
    deck.add_shapes("ppt/layout.xml", "sldLayout", ("", ""), &layout);
    assert_direction("he", &deck, &paragraph, &paragraph);
    assert_direction("en", &deck, &paragraph, &to(r#"algn="l" rtl="0""#));

    // What a style says about its level comes before what it says about all.
    let of_all = r#"<a:lstStyle><a:defPPr algn="ctr" rtl="1"/>"#;
    let style = level(r#" algn="r""#).replace("<a:lstStyle>", of_all);
    let layout = slide(&style).replace(&paragraph, "");
    deck.add_shapes("ppt/layout.xml", "sldLayout", ("", ""), &layout);
    assert_direction("he", &deck, &paragraph, &paragraph);
    assert_direction("en", &deck, &paragraph, &to(r#"algn="l" rtl="0""#));
}

#[test]
fn values_in_charts_have_nothing_but_their_text() {
    let chart = |[name, format, value]: [&str; 3]| {
        let names = format!("<c:strCache><c:pt><c:v>{name}</c:v></c:pt></c:strCache>");
        let format = format!("<c:formatCode>{format}</c:formatCode>");
        let values = format!("<c:numCache>{format}<c:pt><c:v>{value}</c:v></c:pt></c:numCache>");
        format!("<c:chartSpace{NAMESPACES}>{names}{values}</c:chartSpace>")
    };
    let mut deck = Deck::new(&[""]);
    let path = "ppt/chart.xml";
    let before = chart(["North", "0.0&quot;x&quot;", "1.5"]);
    deck.add_linked(SLIDE, "chart", path, CHART, &before);
    let options = [
        "translatePowerpointCachedChartStrings.b=true",
        "translatePowerpointCachedChartNumbers.b=true",
    ];
    let targets = [" P & P ", " 0,0", "1,5"];
    let merged = merge(&filter(&options), "pl", &deck.file(), &targets);
    assert_eq!(merged.issues, []);
    assert_eq!(merged.part(path), chart([" P &amp; P ", " 0,0", "1,5"]));
}

#[test]
fn values_in_charts_keep_their_tags() {
    let chart = |name: &str| {
        let uri = "http://schemas.openxmlformats.org/drawingml/2006/chart";
        let own = format!(r#"<x:v xmlns:x="{uri}">{name}</x:v>"#);
        let cache = format!("<c:strCache>{own}<c:v>{name}</c:v></c:strCache>");
        format!("<c:chartSpace{NAMESPACES}>{cache}</c:chartSpace>")
    };
    let mut deck = Deck::new(&[""]);
    let path = "ppt/chart.xml";
    deck.add_linked(SLIDE, "chart", path, CHART, &chart("a<c:v>b</c:v>"));
    let options = ["translatePowerpointCachedChartStrings.b=true"];
    let merged = merge(&filter(&options), "pl", &deck.file(), &["C", "C"]);
    assert_eq!(merged.issues, []);
    assert_eq!(merged.part(path), chart("C"));
}

/// Like PowerPoint's own template: the numbers of the master are not those of the layout.
#[test]
fn placeholders_find_the_master_by_their_purpose() {
    let level = |side: &str| format!(r#"<a:lstStyle><a:lvl1pPr algn="{side}"/></a:lstStyle>"#);
    let shape = |kind: &str, index: u32, body: &str| {
        shape_with(index, "", &format!(r#"<p:ph{kind} idx="{index}"/>"#), body)
    };
    let text = paragraph(&run("", "", "x"));
    let kinds = [
        ("dt", "l"),
        ("ftr", "ctr"),
        ("sldNum", "r"),
        ("body", "ctr"),
    ];
    let master: String = (1..)
        .zip(kinds)
        .map(|(index, (kind, side))| shape(&format!(r#" type="{kind}""#), index, &level(side)))
        .collect();
    let part = |body: &str| -> String {
        let shapes = (10..).zip(kinds);
        let shapes =
            shapes.map(|(index, (kind, _))| shape(&format!(r#" type="{kind}""#), index, body));
        shapes.collect()
    };
    // This one says its type only in the layout, which has a side for it.
    let mut deck = Deck::new(&[&(part(&text) + &shape("", 20, &text))]);
    deck.add_master(&master, "");
    let layout = part("") + &shape(r#" type="body""#, 20, &level("r"));
    deck.add_shapes("ppt/layout.xml", "sldLayout", ("", ""), &layout);
    let sides = |language: &str, file: &[u8]| {
        let merged = merge(&filter(&[]), language, file, &["x"]);
        let xml = merged.part(SLIDE);
        let found = xml.split("<a:pPr ").skip(1);
        let found = found.map(|tag| tag.split("/>").next().unwrap().to_owned());
        (found.collect::<Vec<_>>(), merged.file)
    };
    let (hebrew, file) = sides("he", &deck.file());
    let (right, left) = (r#"algn="r" rtl="1""#, r#"algn="l" rtl="1""#);
    assert_eq!(hebrew, [right, r#"rtl="1""#, left, r#"rtl="1""#, left]);
    let (english, _) = sides("en", &file);
    let back = [r#"algn="l" rtl="0""#, r#"rtl="0""#, r#"algn="r" rtl="0""#];
    assert_eq!(english, [back[0], back[1], back[2], back[1], back[2]]);
}

#[test]
fn tables_change_their_direction() {
    let cell = format!(
        "<a:tr><a:tc><a:txBody>{}</a:txBody></a:tc></a:tr>",
        paragraph(&run("", "", "x"))
    );
    let table = |properties: &str| format!("<a:tbl>{properties}{cell}</a:tbl>");
    let frame = |table: &str| {
        format!(r#"<p:graphicFrame><p:cNvPr id="4" name=""/>{table}</p:graphicFrame>"#)
    };
    let turned = cell.replace("<a:p>", r#"<a:p><a:pPr algn="r" rtl="1"/>"#);
    for (from, to) in [
        ("", r#"<a:tblPr rtl="1"/>"#),
        (
            r#"<a:tblPr bandRow="1"/>"#,
            r#"<a:tblPr rtl="1" bandRow="1"/>"#,
        ),
        (r#"<a:tblPr rtl="0"/>"#, r#"<a:tblPr rtl="1"/>"#),
    ] {
        let from = table(from);
        let to = table(to).replace(&cell, &turned);
        assert_direction("he", &Deck::new(&[&frame(&from)]), &from, &to);
    }
}

#[test]
fn columns_of_a_text_change_their_order() {
    let slide = |attributes: &str| {
        let columns = format!("<a:bodyPr{attributes}/>");
        let content = paragraph(&format!(r#"<a:pPr algn="ctr"/>{}"#, run("", "", "x")));
        let shape = shape_with(1, "", "", &content);
        Deck::new(&[&shape.replace("<a:bodyPr/>", &columns)])
    };
    let merged = |language: &str, attributes: &str| {
        let xml = merge(&filter(&[]), language, &slide(attributes).file(), &["x"]).part(SLIDE);
        let start = xml.find("<a:bodyPr").unwrap() + "<a:bodyPr".len();
        xml[start..].split("/>").next().unwrap().to_owned()
    };
    assert_eq!(merged("he", r#" numCol="2""#), r#" rtlCol="1" numCol="2""#);
    assert_eq!(
        merged("he", r#" rtlCol="0" numCol="2""#),
        r#" rtlCol="1" numCol="2""#
    );
    assert_eq!(
        merged("he", r#" rtlCol="0" numCol="1""#),
        r#" rtlCol="0" numCol="1""#
    );
    assert_eq!(
        merged("en", r#" rtlCol="1" numCol="3""#),
        r#" rtlCol="0" numCol="3""#
    );
    assert_eq!(merged("pl", r#" numCol="2""#), r#" numCol="2""#);
}

#[test]
fn the_language_of_texts_changes() {
    let text = |language: &str, text: &str| run(&format!(r#" lang="{language}""#), "", text);
    let shapes = |languages: [&str; 3], one: &str| {
        let shape = |language, one| shape_with(1, "", "", &paragraph(&text(language, one)));
        [
            shape(languages[0], one),
            shape(languages[1], "b"),
            shape(languages[2], "c"),
        ]
        .concat()
    };
    let deck = Deck::new(&[&shapes(["en-US", "en-GB", "de-DE"], "a"), &shape("d")]);
    let merged = merge(&filter(&[]), "pl", &deck.file(), &["ż"]);
    let expected = shapes(["pl", "pl", "de-DE"], "ż");
    assert!(
        merged.part(SLIDE).contains(&expected),
        "{}",
        merged.part(SLIDE)
    );
}
