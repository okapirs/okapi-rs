//! The texts of PowerPoint documents. The whole of a document is checked against Tikal in
//! `okapi-cli`.

use std::collections::BTreeMap;

use okapi_core::Params;
use okapi_openxml::{Package, PackageError, PartEvent, PowerPointConfig, PowerPointFilter};

mod common;
#[path = "common/fragments.rs"]
mod fragments;
#[path = "powerpoint/merge.rs"]
mod merge;

use fragments::show;

const NAMESPACES: &str = concat!(
    r#" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#,
    r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#,
    r#" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main""#,
    r#" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart""#,
    r#" xmlns:dgm="http://schemas.openxmlformats.org/drawingml/2006/diagram""#,
);
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAIN: &str = "ppt/presentation.xml";

/// A document with two slides, which share a layout and a master.
struct Deck {
    /// Path, content type and XML.
    parts: Vec<(String, String, String)>,
    /// What each part refers to: identifier, type, target.
    links: BTreeMap<String, Vec<(String, String, String)>>,
}

impl Deck {
    /// Gets the shapes of the slides.
    fn new(slides: &[&str]) -> Self {
        let mut deck = Self::empty();
        deck.add_layout("ppt/layout.xml", "", "");
        for (number, shapes) in (1..).zip(slides) {
            deck.add_slide(number, "", shapes);
        }
        deck
    }

    /// Without any slides, layouts or masters.
    fn empty() -> Self {
        let mut links = BTreeMap::new();
        let main = ("r0", format!("{OFFICE}/officeDocument"), MAIN);
        let main = (main.0.to_owned(), main.1, main.2.to_owned());
        links.insert(String::new(), vec![main]);
        links.insert(MAIN.to_owned(), Vec::new());
        let parts = Vec::new();
        Self { parts, links }
    }

    fn add(&mut self, path: &str, kind: &str, xml: String) -> &mut Self {
        let kind = format!("application/vnd.openxmlformats-{kind}+xml");
        self.parts.retain(|(known, ..)| known != path);
        self.parts.push((path.to_owned(), kind, xml));
        self
    }

    /// Adds something that is like a slide.
    fn add_shapes(&mut self, path: &str, element: &str, more: (&str, &str), shapes: &str) {
        let kind = match element {
            "sld" => "slide",
            "sldLayout" => "slideLayout",
            "sldMaster" => "slideMaster",
            "notes" => "notesSlide",
            other => other,
        };
        let (attributes, after) = more;
        let xml = format!(
            "<p:{element}{NAMESPACES}{attributes}><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld>{after}</p:{element}>"
        );
        self.add(path, &format!("officedocument.presentationml.{kind}"), xml);
    }

    fn add_slide(&mut self, number: usize, attributes: &str, shapes: &str) -> &mut Self {
        let path = format!("ppt/slide{number}.xml");
        self.add_shapes(&path, "sld", (attributes, ""), shapes);
        self.link(MAIN, "slide", &path);
        self.link(&path, "slideLayout", "ppt/layout.xml")
    }

    /// Adds a layout, and the master with styles unless it is there.
    fn add_layout(&mut self, path: &str, shapes: &str, styles: &str) -> &mut Self {
        self.add_shapes(path, "sldLayout", ("", ""), shapes);
        self.add_master("", styles);
        self.link(path, "slideMaster", "ppt/master.xml");
        self.link("ppt/master.xml", "slideLayout", path)
    }

    fn add_master(&mut self, shapes: &str, styles: &str) -> &mut Self {
        let path = "ppt/master.xml";
        let is_there = self.parts.iter().any(|(known, ..)| known == path);
        self.add_shapes(path, "sldMaster", ("", styles), shapes);
        if !is_there {
            self.link(MAIN, "slideMaster", path);
        }
        self
    }

    fn link(&mut self, from: &str, kind: &str, to: &str) -> &mut Self {
        let links = self.links.entry(from.to_owned()).or_default();
        let id = format!("r{}", links.len());
        links.push((id, format!("{OFFICE}/{kind}"), format!("/{to}")));
        self
    }

    /// Adds a part that a slide or such refers to.
    fn add_linked(
        &mut self,
        from: &str,
        kind: &str,
        path: &str,
        content: &str,
        xml: &str,
    ) -> &mut Self {
        self.link(from, kind, path);
        self.add(path, content, xml.to_owned())
    }

    fn file(&self) -> Vec<u8> {
        let mut lists = String::new();
        for (kind, element) in [
            ("slideMaster", "sldMasterId"),
            ("notesMaster", "notesMasterId"),
            ("slide", "sldId"),
        ] {
            for (id, known, _) in &self.links[MAIN] {
                if known.ends_with(&format!("/{kind}")) {
                    lists += &format!(r#"<p:{element} r:id="{id}"/>"#);
                }
            }
        }
        let mut files = Vec::new();
        let mut types = format!(r#"<Override PartName="/{MAIN}" ContentType="{MAIN_TYPE}"/>"#);
        for (path, kind, xml) in &self.parts {
            types += &format!(r#"<Override PartName="/{path}" ContentType="{kind}"/>"#);
            files.push((path.clone(), xml.clone()));
        }
        for (path, links) in &self.links {
            let links = links.iter().map(|(id, kind, target)| {
                let mode = match target.contains("://") {
                    true => r#" TargetMode="External""#,
                    false => "",
                };
                format!(r#"<Relationship Id="{id}" Type="{kind}" Target="{target}"{mode}/>"#)
            });
            let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
            let path = format!("{directory}/_rels/{name}.rels");
            files.push((
                path.trim_start_matches('/').to_owned(),
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#,
                    links.collect::<String>()
                ),
            ));
        }
        let main = format!("<p:presentation{NAMESPACES}><p:x>{lists}</p:x></p:presentation>");
        files.push((MAIN.to_owned(), main));
        let types = format!(
            concat!(
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
                r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
                "{}</Types>"
            ),
            types
        );
        files.push(("[Content_Types].xml".to_owned(), types));
        let files = files.iter().map(|(path, xml)| (&**path, &**xml));
        common::zip(&files.collect::<Vec<_>>(), common::Style::default())
    }
}

const MAIN_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml";
const COMMENTS: &str = "officedocument.presentationml.comments";
const CHART: &str = "officedocument.drawingml.chart";
const DIAGRAM: &str = "officedocument.drawingml.diagramData";
const PROPERTIES: &str = "package.core-properties";

fn filter(options: &[&str]) -> PowerPointFilter {
    let params = Params::parse(&format!("#v1\n{}\n", options.join("\n")));
    PowerPointFilter::with_config(PowerPointConfig::from_params(&params).unwrap()).unwrap()
}

fn try_texts(filter: &PowerPointFilter, file: &[u8]) -> Result<Vec<String>, PackageError> {
    let mut texts = Vec::new();
    filter.extract(&Package::new(file)?, &mut |event| {
        if let PartEvent::TextUnit(unit) = event {
            texts.push(show(&unit.source));
        }
    })?;
    Ok(texts)
}

fn texts(options: &[&str], deck: &Deck) -> Vec<String> {
    try_texts(&filter(options), &deck.file()).unwrap()
}

/// A run with attributes and elements for its formatting.
fn run(attributes: &str, elements: &str, text: &str) -> String {
    format!("<a:r><a:rPr{attributes}>{elements}</a:rPr><a:t>{text}</a:t></a:r>")
}

fn paragraph(content: &str) -> String {
    format!("<a:p>{content}</a:p>")
}

/// A shape with an identifier, more attributes, what it is for and what is in its text.
fn shape_with(id: u32, attributes: &str, kind: &str, body: &str) -> String {
    format!(
        concat!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{}" name="n"{}/><p:cNvSpPr/><p:nvPr>{}</p:nvPr></p:nvSpPr>"#,
            "<p:txBody><a:bodyPr/>{}</p:txBody></p:sp>"
        ),
        id, attributes, kind, body
    )
}

fn shape(text: &str) -> String {
    shape_with(7, "", "", &paragraph(&run("", "", text)))
}

/// A list style that makes all text of the first level bold, or something else.
fn style(formatting: &str) -> String {
    format!("<a:lstStyle><a:lvl1pPr><a:defRPr{formatting}/></a:lvl1pPr></a:lstStyle>")
}

const HIDDEN: &str = r#" hidden="1""#;
const BOLD: &str = r#" b="1""#;

#[test]
fn masters_and_layouts_come_before_the_slides_in_their_order() {
    let mut deck = Deck::empty();
    deck.add_layout("ppt/layout10.xml", &shape("ten"), "")
        .add_layout("ppt/layout9.xml", &shape("nine"), "")
        .add_layout("ppt/layout.xml", &shape("unused"), "")
        .add_master(&shape("master"), "");
    for (number, layout) in [(2, "10"), (1, "9")] {
        let path = format!("ppt/slide{number}.xml");
        deck.add_shapes(&path, "sld", ("", ""), &shape(&path));
        deck.link(MAIN, "slide", &path);
        deck.link(&path, "slideLayout", &format!("ppt/layout{layout}.xml"));
    }
    let slides = ["ppt/slide2.xml", "ppt/slide1.xml"];
    let all = [&["master", "nine", "ten"][..], &slides].concat();
    assert_eq!(texts(&[], &deck), all);
    let without = ["bPreferenceTranslatePowerpointMasters.b=false"];
    assert_eq!(texts(&without, &deck), slides);
}

#[test]
fn codes_are_numbered_and_fields_and_line_breaks_are_codes() {
    let content = [
        run("", "", "a "),
        run(BOLD, "", "b"),
        "<a:br/>".to_owned(),
        r#"<a:fld id="{0}" type="slidenum"><a:rPr/><a:t>3</a:t></a:fld>"#.to_owned(),
        run("", "", " c"),
    ];
    let deck = Deck::new(&[&shape_with(1, "", "", &paragraph(&content.concat()))]);
    let found = texts(&[], &deck);
    assert_eq!(found, ["a [1]b[2/][/1] c"]);
}

/// Formatting that a text has from its place makes no code.
#[test]
fn formatting_can_come_from_the_layout_and_the_master() {
    let title = r#"<p:ph type="title"/>"#;
    let slide = |kind| {
        let text = paragraph(&(run(BOLD, "", "one") + &run(r#" b="0""#, "", "two")));
        shape_with(2, "", kind, &text)
    };
    let shapes = [slide(title), slide(r#"<p:ph type="body"/>"#), slide("")];
    let mut deck = Deck::new(&[&shapes.concat()]);
    let found = texts(&[], &deck);
    assert_eq!(found.len(), 3);
    assert!(found.iter().all(|text| *text == found[0]));

    let styles = |element: &str| {
        let style = style(BOLD).replace("a:lstStyle", element);
        format!("<p:txStyles>{style}</p:txStyles>")
    };
    deck.add_master("", &styles("p:titleStyle"));
    let of_master = texts(&[], &deck);
    assert_ne!(of_master[0], found[0]);
    assert_eq!(of_master[1..], found[1..]);

    deck.add_master("", "");
    let layout = shape_with(2, "", title, &style(BOLD));
    deck.add_shapes("ppt/layout.xml", "sldLayout", ("", ""), &layout);
    assert_eq!(texts(&[], &deck), of_master);
}

/// Okapi only does this the first time it needs the layout.
#[test]
fn the_layout_counts_before_the_master() {
    let title = r#"<p:ph type="ctrTitle"/>"#;
    let text = paragraph(&(run("", "", "Big ") + &run(r#" sz="4400""#, "", "small")));
    let slide = shape_with(2, "", title, &text);
    let mut deck = Deck::new(&[&slide, &slide]);
    let styles = style(r#" sz="4400""#).replace("a:lstStyle", "p:titleStyle");
    deck.add_master("", &format!("<p:txStyles>{styles}</p:txStyles>"));
    assert_eq!(texts(&[], &deck), ["Big small"; 2]);
    let layout = shape_with(2, "", title, &style(r#" sz="6000""#));
    deck.add_shapes("ppt/layout.xml", "sldLayout", ("", ""), &layout);
    assert_eq!(texts(&[], &deck), ["Big [1]small[/1]"; 2]);
}

#[test]
fn hidden_slides_and_shapes_are_left_out() {
    let group = |attributes: &str, shapes: &str| {
        format!(
            r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="3" name=""{attributes}/></p:nvGrpSpPr>{shapes}</p:grpSp>"#
        )
    };
    let hidden_shape = shape_with(4, HIDDEN, "", &paragraph(&run("", "", "hidden")));
    let shapes = [
        shape("a"),
        hidden_shape,
        // Okapi forgets that the outer group is hidden after the inner one.
        group(HIDDEN, &(group("", &shape("inner")) + &shape("after"))),
        group("", &shape("b")),
        shape("c"),
    ];
    let mut deck = Deck::new(&[&shapes.concat()]);
    deck.add_slide(2, r#" show="0""#, &shape("second"));
    let notes = "ppt/notes.xml";
    deck.add_shapes(notes, "notes", ("", ""), &shape("notes"));
    deck.link("ppt/slide2.xml", "notesSlide", notes);
    assert_eq!(texts(&[], &deck), ["a", "b", "c"]);
    let with_hidden = texts(&["bPreferenceTranslatePowerpointHidden.b=true"], &deck);
    assert_eq!(
        with_hidden,
        ["a", "hidden", "inner", "after", "b", "c", "second", "notes"]
    );

    // A part that another slide shows as well stays.
    deck.link("ppt/slide1.xml", "notesSlide", notes);
    assert_eq!(texts(&[], &deck), ["a", "b", "c", "notes"]);
}

#[test]
fn only_some_slides_can_be_translated() {
    let mut deck = Deck::new(&[&shape("first"), &shape("second"), &shape("third")]);
    deck.add_master(&shape("master"), "");
    let xml = format!(
        "<c:chartSpace{NAMESPACES}><c:rich>{}</c:rich></c:chartSpace>",
        paragraph(&run("", "", "chart"))
    );
    deck.add_linked("ppt/slide2.xml", "chart", "ppt/chart.xml", CHART, &xml);
    let number = |number| {
        let number = format!("sln0={number}");
        let options = [
            "bPreferencePowerpointIncludedSlideNumbersOnly.b=true",
            "tsPowerpointIncludedSlideNumbers.i=1",
            &number,
        ];
        texts(&options, &deck)
    };
    assert_eq!(number(2), ["master", "second", "chart"]);
    assert_eq!(number(3), ["master", "third"]);
    assert_eq!(number(4), <[&str; 0]>::default());
    let charts = texts(&["translatePowerpointCharts.b=false"], &deck);
    assert_eq!(charts, ["master", "first", "second", "third"]);
}

#[test]
fn placeholders_of_masters_can_be_left_out() {
    let click = shape_with(
        2,
        "",
        r#"<p:ph type="title"/>"#,
        &paragraph(&run("", "", "Click")),
    );
    let mut deck = Deck::new(&[&click.replace("Click", "Title")]);
    deck.add_master(&(click + &shape("Company")), "");
    assert_eq!(texts(&[], &deck), ["Click", "Company", "Title"]);
    let ignore = ["bPreferenceIgnorePlaceholdersInPowerpointMasters.b=true"];
    assert_eq!(texts(&ignore, &deck), ["Company", "Title"]);
}

/// A document with a part of each kind, which belong to the first of two slides.
fn deck_with_everything() -> Deck {
    let mut deck = Deck::new(&[&shape("first"), &shape("second")]);
    let slide = "ppt/slide1.xml";
    let text = |text| paragraph(&run("", "", text));
    let comment = |text: &str| format!("<p:cm><p:text>{text}</p:text></p:cm>");
    let xml = format!(
        "<p:cmLst{NAMESPACES}>{}{}</p:cmLst>",
        comment("a &lt; b"),
        comment("")
    );
    deck.add_linked(slide, "comments", "ppt/comment.xml", COMMENTS, &xml);
    deck.add_shapes("ppt/notes.xml", "notes", ("", ""), &shape("notes"));
    deck.link(slide, "notesSlide", "ppt/notes.xml");
    let xml = format!(
        "<c:chartSpace{NAMESPACES}><c:rich>{}</c:rich></c:chartSpace>",
        text("chart")
    );
    deck.add_linked(slide, "chart", "ppt/chart.xml", CHART, &xml);
    let xml = format!(
        "<dgm:dataModel{NAMESPACES}><dgm:t>{}</dgm:t></dgm:dataModel>",
        text("diagram")
    );
    deck.add_linked(slide, "diagramData", "ppt/diagram.xml", DIAGRAM, &xml);
    let links = deck.links.get_mut(slide).unwrap();
    let address = "https://example.com/?a&amp;b".to_owned();
    links.push(("link".to_owned(), format!("{OFFICE}/hyperlink"), address));
    let xml = r#"<cp:p xmlns:cp="urn:cp" xmlns:dc="urn:dc"><dc:title>Title</dc:title></cp:p>"#;
    deck.add("docProps/core.xml", PROPERTIES, xml.to_owned());
    let core =
        "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
    let link = (
        "core".to_owned(),
        core.to_owned(),
        "docProps/core.xml".to_owned(),
    );
    deck.links.get_mut("").unwrap().push(link);
    deck
}

#[test]
fn other_parts_follow_the_slides_or_come_with_them() {
    let deck = deck_with_everything();
    let after = [
        "first", "second", "a < b", "notes", "chart", "diagram", "Title",
    ];
    assert_eq!(texts(&[], &deck), after);

    let link = "https://example.com/?a&amp;b";
    let ordered = [
        "reorderPowerpointDocProperties.b=true",
        "reorderPowerpointRelationships.b=true",
        "reorderPowerpointDiagramData.b=true",
        "reorderPowerpointCharts.b=true",
        "bPreferenceReorderPowerpointNotes.b=true",
        "reorderPowerpointComments.b=true",
        "bExtractExternalHyperlinks.b=true",
    ];
    let expected = [
        "Title", "first", link, "diagram", "chart", "notes", "a < b", "second",
    ];
    assert_eq!(texts(&ordered, &deck), expected);

    let off = [
        "translatePowerpointDocProperties.b=false",
        "translatePowerpointComments.b=false",
        "bPreferenceTranslatePowerpointNotes.b=false",
        "translatePowerpointCharts.b=false",
        "translatePowerpointDiagramData.b=false",
    ];
    assert_eq!(texts(&off, &deck), ["first", "second"]);
}

#[test]
fn texts_that_charts_copied_from_their_workbook_are_optional() {
    let cache = concat!(
        "<c:cat><c:strCache><c:pt><c:v>East &amp; West</c:v></c:pt><c:pt><c:v> </c:v></c:pt></c:strCache></c:cat>",
        "<c:val><c:numCache><c:formatCode>0.0</c:formatCode><c:pt><c:v>1.5</c:v></c:pt></c:numCache></c:val>",
        r#"<c:externalData r:id="r0"/>"#,
    );
    let mut deck = Deck::new(&[""]);
    let xml = format!("<c:chartSpace{NAMESPACES}>{cache}</c:chartSpace>");
    deck.add_linked("ppt/slide1.xml", "chart", "ppt/chart.xml", CHART, &xml);
    deck.link("ppt/chart.xml", "package", "ppt/book.xlsx");
    assert_eq!(texts(&[], &deck), <[&str; 0]>::default());
    let strings = "translatePowerpointCachedChartStrings.b=true";
    let numbers = "translatePowerpointCachedChartNumbers.b=true";
    assert_eq!(texts(&[strings], &deck), ["East & West"]);
    assert_eq!(
        texts(&[strings, numbers], &deck),
        ["East & West", "0.0", "1.5"]
    );

    let mut notes = Vec::new();
    let file = deck.file();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let of_unit = &unit.meta.as_ref().unwrap().notes;
            notes.extend(of_unit.iter().map(|note| note.text.clone()));
        }
    };
    let package = Package::new(&file).unwrap();
    filter(&[strings]).extract(&package, &mut sink).unwrap();
    assert_eq!(notes, ["Source: ppt/book.xlsx"]);
}

#[test]
fn broken_documents_are_errors() {
    let mut deck = Deck::new(&[""]);
    deck.add(
        "ppt/slide1.xml",
        "officedocument.presentationml.slide",
        "<p:sld".to_owned(),
    );
    assert!(try_texts(&filter(&[]), &deck.file()).is_err());

    // A merge into Hebrew reads this attribute, but not one into Polish.
    let text = paragraph(r#"<a:pPr algn=l"r"/><a:r><a:t>x</a:t></a:r>"#);
    let deck = Deck::new(&[&shape(&text)]);
    assert!(try_texts(&filter(&[]), &deck.file()).is_err());

    // The presentation names a slide that has no part.
    let mut deck = Deck::new(&["", ""]);
    deck.parts.retain(|(path, ..)| path != "ppt/slide2.xml");
    assert!(try_texts(&filter(&[]), &deck.file()).is_err());

    let params = Params::parse("#v1\nremoveEmbeddedExcel.b=true\n");
    let error = PowerPointConfig::from_params(&params).unwrap_err();
    assert!(error.to_string().contains("removeEmbeddedExcel"));
}
