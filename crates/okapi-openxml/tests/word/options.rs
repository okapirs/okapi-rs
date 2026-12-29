//! The options that are off by default.

use okapi_core::{FilterError, IssueKind, Params, TranslatedUnit, Translations};
use okapi_openxml::{Package, PartEvent, WordConfig, WordFilter};

use super::merge::{Merged, merge_with};
use super::{NAMESPACES, WORD, document, document_with, paragraph, run, units_with};

const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn filter(options: &[&str]) -> WordFilter {
    let params = format!("#v1\n{}\n", options.join("\n"));
    let config = WordConfig::from_params(&Params::parse(&params)).unwrap();
    WordFilter::with_config("en", config).unwrap()
}

fn texts(filter: &WordFilter, file: &[u8]) -> Vec<String> {
    let units = units_with(filter, file).unwrap().into_iter();
    units.map(|(_, text)| text).collect()
}

fn merge(filter: &WordFilter, file: &[u8], targets: &[&str]) -> Merged {
    merge_with(filter, "pl", file, targets)
}

/// A paragraph with properties.
fn item(properties: &str, text: &str) -> String {
    format!("<w:p><w:pPr>{properties}</w:pPr>{}</w:p>", run("", text))
}

/// A `<w:numPr>`.
fn list(list: &str, level: &str) -> String {
    let element = |name, value: &str| match value {
        "" => String::new(),
        _ => format!(r#"<w:{name} w:val="{value}"/>"#),
    };
    let (level, list) = (element("ilvl", level), element("numId", list));
    format!("<w:numPr>{level}{list}</w:numPr>")
}

/// A document whose lists 1 and 2 have the levels `one-0`, `one-1` and so on.
fn document_with_lists(body: &str, styles: &str) -> Vec<u8> {
    let level = |text: &str, level: usize| {
        format!(r#"<w:lvl w:ilvl="{level}"><w:lvlText w:val="{text}-{level} %1"/></w:lvl>"#)
    };
    let mut numbering = String::new();
    for (id, name) in [(1, "one"), (2, "two")] {
        let levels: String = (0..3).map(|number| level(name, number)).collect();
        numbering += &format!(r#"<w:abstractNum w:abstractNumId="{id}">{levels}</w:abstractNum>"#);
    }
    let own = format!(
        r#"<w:lvlOverride w:ilvl="1">{}</w:lvlOverride>"#,
        level("own", 1)
    );
    for (id, own) in [(1, ""), (2, &*own)] {
        numbering +=
            &format!(r#"<w:num w:numId="{id}"><w:abstractNumId w:val="{id}"/>{own}</w:num>"#);
    }
    let numbering = format!("<w:numbering{NAMESPACES}>{numbering}</w:numbering>");
    let kind = format!("{WORD}.numbering+xml");
    let relationship =
        format!(r#"<Relationship Id="r2" Type="{OFFICE}/numbering" Target="numbering.xml"/>"#);
    let part = ("word/numbering.xml", &*kind, &*numbering);
    document_with(body, styles, "", &[part], &relationship)
}

#[test]
fn lists_that_paragraphs_use_have_texts() {
    let lists = filter(&["translateWordNumberingLevelText.b=true"]);
    let body = [item(&list("2", "1"), "a"), item(&list("1", ""), "b")].concat();
    let file = document_with_lists(&body, "");
    // The definitions come first, and then what the lists change in them.
    assert_eq!(texts(&lists, &file), ["a", "b", "one-0 [1/]", "own-1 [1/]"]);
    assert_eq!(texts(&filter(&[]), &file), ["a", "b"]);

    let merged = merge(&lists, &file, &["a", "b", "[1/]. \"<1>\""]);
    assert_eq!(merged.issues, []);
    assert_eq!(merged.body(), body);
    let numbering = merged.part("word/numbering.xml");
    let before = document_with_lists("", "");
    let before = merge(&lists, &before, &[]).part("word/numbering.xml");
    let expected = before.replace("one-0 %1", "%1. &quot;&lt;1&gt;&quot;");
    assert_eq!(numbering, expected);
}

#[test]
fn a_paragraph_counts_before_its_style() {
    let lists = filter(&["translateWordNumberingLevelText.b=true"]);
    let style = |id: &str, more: &str, list: &str| {
        format!(
            r#"<w:style w:type="paragraph" w:styleId="{id}">{more}<w:pPr>{list}</w:pPr></w:style>"#
        )
    };
    let styles = [
        style("A", "", &list("1", "")),
        style("B", r#"<w:basedOn w:val="A"/>"#, &list("", "2")),
    ];
    let of = |style: &str, own: &str| {
        let body = item(&format!(r#"<w:pStyle w:val="{style}"/>{own}"#), "a");
        let texts = texts(&lists, &document_with_lists(&body, &styles.concat()));
        texts[1..].join(", ")
    };
    assert_eq!(of("A", ""), "one-0 [1/]");
    assert_eq!(of("B", ""), "one-2 [1/]");
    assert_eq!(of("A", &list("2", "0")), "two-0 [1/]");
    assert_eq!(of("A", &list("0", "")), "");
}

#[test]
fn styles_in_a_circle_have_the_same_list_in_any_order() {
    let lists = filter(&["translateWordNumberingLevelText.b=true"]);
    let style = |id: &str, parent: &str, list: &str| {
        format!(
            r#"<w:style w:type="paragraph" w:styleId="{id}"><w:basedOn w:val="{parent}"/><w:pPr>{list}</w:pPr></w:style>"#
        )
    };
    let styles = [
        style("A", "B", &list("1", "")),
        style("B", "C", &list("", "2")),
        style("C", "A", ""),
        style("D", "C", ""),
    ];
    for order in [
        ["A", "B", "C", "D"],
        ["D", "C", "B", "A"],
        ["B", "D", "A", "C"],
    ] {
        let body = order.map(|style| item(&format!(r#"<w:pStyle w:val="{style}"/>"#), "a"));
        let file = document_with_lists(&body.concat(), &styles.concat());
        assert_eq!(texts(&lists, &file)[4..], ["one-2 [1/]"], "{order:?}");
    }
}

#[test]
fn a_part_is_read_once() {
    let lists = filter(&["translateWordNumberingLevelText.b=true"]);
    let numbering =
        format!(r#"<Relationship Id="r2" Type="{OFFICE}/numbering" Target="document.xml"/>"#);
    let file = document_with(&item("", "a"), "", "", &[], &numbering);
    assert_eq!(texts(&lists, &file), ["a"]);
}

#[test]
fn rules_for_codes_know_all_line_ends() {
    let options = [
        "useCodeFinder.b=true",
        "codeFinderRules.count.i=1",
        r"codeFinderRules.rule0=^\w+",
    ];
    let file = document(&item("", "First line\u{2028}Second line"), "", "");
    assert_eq!(
        texts(&filter(&options), &file),
        ["[1/] line\u{2028}[2/] line"]
    );
}

#[test]
fn addresses_of_links_are_texts() {
    let links = filter(&["bExtractExternalHyperlinks.b=true"]);
    let link = |address: &str, mode: &str| {
        format!(r#"<Relationship Id="r2" Type="{OFFICE}/hyperlink" Target="{address}"{mode}/>"#)
    };
    let external = r#" TargetMode="External""#;
    let relationships = [link("https://a/?b=1&amp;c", external), link("d.xml", "")].concat();
    let file = document_with("", "", "", &[], &relationships);
    assert_eq!(texts(&links, &file), ["https://a/?b=1&amp;c"]);
    assert_eq!(texts(&filter(&[]), &file), [""; 0]);

    let name = "word/_rels/document.xml.rels";
    let before = merge(&links, &file, &["https://a/?b=1&amp;c"]).part(name);
    // With the escapes of XML, or without them.
    for target in ["https://pl/?b=1&amp;c", "https://pl/?b=1&c"] {
        let merged = merge(&links, &file, &[target]);
        assert_eq!(
            merged.part(name),
            before.replace("https://a/", "https://pl/")
        );
        assert_eq!(merged.issues, []);
    }
}

#[test]
fn links_of_the_package_come_first() {
    let links = filter(&["bExtractExternalHyperlinks.b=true"]);
    let link = format!(
        r#"<Relationship Id="r9" Type="{OFFICE}/hyperlink" Target="https://a/" TargetMode="External"/>"#
    );
    let file = document_with("", "", "", &[], &link);
    let package = Package::new(&file).unwrap();
    let root = package.read("_rels/.rels").unwrap().text;
    let root = root.replace("</Relationships>", &format!("{link}</Relationships>"));
    let file = package
        .replace(&[("_rels/.rels", root.as_bytes())])
        .unwrap();
    let mut parts = Vec::new();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::StartPart(name) = event {
            parts.push(name.to_owned());
        }
    };
    let package = Package::new(&file).unwrap();
    links.extract(&package, &mut sink).unwrap();
    let expected = [
        "_rels/.rels",
        "word/_rels/document.xml.rels",
        "word/document.xml",
    ];
    assert_eq!(parts[..3], expected);
}

const FINDER: [&str; 3] = [
    "useCodeFinder.b=true",
    "codeFinderRules.count.i=1",
    r"codeFinderRules.rule0=\{[a-z]*\}",
];

#[test]
fn what_a_rule_finds_is_a_code() {
    let finder = filter(&FINDER);
    let old = paragraph(&[run("", "Hi {a}, "), run("<w:b/>", "see {b}"), run("", "!")]);
    let file = document(&old, "", "");
    assert_eq!(texts(&finder, &file), ["Hi [2/], [1]see [3/][/1]!"]);

    let bold = |before: &str, text: &str, after: &str| {
        paragraph(&[run("", before), run("<w:b/>", text), run("", after)])
    };
    for (target, expected) in [
        ("[1]widzi [3/][/1] [2/]!", bold("", "widzi {b}", " {a}!")),
        ("Cześć, [1]patrz[/1]!", bold("Cześć, ", "patrz", "!")),
        ("[2/][2/][1]x[/1]", bold("{a}{a}", "x", "")),
    ] {
        let merged = merge(&finder, &file, &[target]);
        let is_empty = |text: &str| text.replace(r#" xml:space="preserve""#, "");
        let expected = expected.replace(&run("", ""), "");
        assert_eq!(is_empty(&merged.body()), expected, "{target}");
        assert!(!merged.issues.contains(&IssueKind::NotWritten));
    }
}

#[test]
fn a_rule_finds_codes_in_names_and_lists() {
    let mut options = FINDER.to_vec();
    options.push("translateWordNumberingLevelText.b=true");
    let finder = filter(&options);
    let picture = r#"<w:drawing><wp:docPr xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" name="a {b}"/></w:drawing>"#;
    let old = paragraph(&[format!("<w:r>{picture}</w:r>")]);
    let file = document(&old, "", "");
    let found = texts(&finder, &file);
    let place = found.iter().position(|text| text == "a [1/]").unwrap();
    let mut targets: Vec<&str> = found.iter().map(String::as_str).collect();
    targets[place] = "[1/] \"c\"";
    let merged = merge(&finder, &file, &targets);
    assert_eq!(merged.body(), old.replace("a {b}", "{b} &quot;c&quot;"));
}

#[test]
fn tracked_changes_can_be_an_error() {
    let strict = filter(&["bPreferenceAutomaticallyAcceptRevisions.b=false"]);
    let plain = paragraph(&[run("", "a")]);
    assert_eq!(texts(&strict, &document(&plain, "", "")), ["a"]);
    let changed = format!("<w:p><w:ins>{}</w:ins></w:p>", run("", "a"));
    let file = document(&changed, "", "");
    assert_eq!(texts(&filter(&[]), &file), ["a"]);
    let error = units_with(&strict, &file).unwrap_err().to_string();
    assert!(error.starts_with("word/document.xml: "), "{error}");
    // Okapi reads these.
    for properties in ["<w:rPr><w:del/></w:rPr>", "<w:numPr><w:ins/></w:numPr>"] {
        let file = document(&item(properties, "a"), "", "");
        assert!(units_with(&strict, &file).is_err(), "{properties}");
    }
}

#[test]
fn lists_of_names_can_have_gaps() {
    let config = |options: &str| WordConfig::from_params(&Params::parse(options)).unwrap();
    let gap = config("tsExcludeWordStyles.i=4\nsss0=A\nsss3=B");
    let whole = config("tsExcludeWordStyles.i=2\nsss0=A\nsss1=B");
    assert_eq!(gap, whole);
    assert_ne!(gap, config("tsExcludeWordStyles.i=1\nsss0=A"));
}

/// The text without a code is the one with the fewest properties.
#[test]
fn formatting_that_a_style_has_can_count() {
    let bold = "<w:rPr><w:b/></w:rPr>";
    let style =
        format!(r#"<w:style w:type="paragraph" w:default="1" w:styleId="S">{bold}</w:style>"#);
    let body = paragraph(&[run("<w:b/><w:i/>", "a"), run("<w:strike/>", "b")]);
    let file = document(&body, &style, "");
    assert_eq!(texts(&filter(&[]), &file), ["a[1]b[/1]"]);
    let strict = filter(&["allowWordStyleOptimisation.b=false"]);
    assert_eq!(texts(&strict, &file), ["[1]a[/1]b"]);
    let merged = merge(&strict, &file, &["b[1]a[/1]"]);
    let expected = [run("<w:strike/>", "b"), run("<w:b/><w:i/>", "a")];
    assert_eq!(merged.body(), paragraph(&expected));
}

#[test]
fn options_that_are_missing_are_errors() {
    for option in [
        "bPreferenceAggressiveCleanup.b=true",
        "ignoreWordFontColors.b=true",
        "preserveAsciiAndHighAnsiFontCategoriesOnDetection.b=true",
        "fontMappings.number.i=1",
        "subfilter=okf_html",
    ] {
        let params = Params::parse(&format!("#v1\n{option}\n"));
        let error = WordConfig::from_params(&params).unwrap_err();
        assert!(matches!(error, FilterError::Unsupported(_)), "{option}");
        let name = option.split(['.', '=']).next().unwrap();
        assert!(error.to_string().contains(name), "{error}");
    }
    let off = Params::parse("#v1\nbPreferenceAggressiveCleanup.b=false\nsubfilter=\n");
    assert_eq!(
        WordConfig::from_params(&off).unwrap(),
        WordConfig::default()
    );
}

#[test]
fn a_large_code_from_a_rule_cannot_be_repeated_often() {
    let finder = filter(&FINDER);
    let code = format!("{{{}}}", "a".repeat(200_000));
    let file = document(&paragraph(&[run("", &code)]), "", "");
    let package = Package::new(&file).unwrap();
    let mut translations = Translations::default();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let mut source = unit.source.into_owned();
            // A translation can leave out what the code stands for.
            source.codes[0].data = "".into();
            let mut target = source.clone();
            target.codes = vec![source.codes[0].clone(); 100_000];
            let target = Some(target);
            let translated = TranslatedUnit { source, target };
            translations.units.insert(unit.id.to_string(), translated);
        }
    };
    finder.extract(&package, &mut sink).unwrap();
    assert!(finder.merge(&package, &translations).is_err());
}

/// Few bytes of a translation can stand for much of the document.
#[test]
fn a_code_with_many_codes_in_it_cannot_be_repeated_often() {
    let finder = filter(&[
        "useCodeFinder.b=true",
        "codeFinderRules.count.i=1",
        r"codeFinderRules.rule0=\{.*\}",
    ]);
    let tabs = "<w:r><w:tab/></w:r>".repeat(4000);
    let file = document(&paragraph(&[run("", "{"), tabs, run("", "}")]), "", "");
    let package = Package::new(&file).unwrap();
    let mut translations = Translations::default();
    finder
        .extract(&package, &mut |event| {
            if let PartEvent::TextUnit(unit) = event {
                let source = unit.source.into_owned();
                let mut target = source.clone();
                target.codes = vec![source.codes[0].clone(); 50_000];
                let target = Some(target);
                let translated = TranslatedUnit { source, target };
                translations.units.insert(unit.id.to_string(), translated);
            }
        })
        .unwrap();
    assert!(finder.merge(&package, &translations).is_err());
}

/// The texts of a paragraph with these options.
fn texts_with(options: &[&str], runs: &[String]) -> String {
    let styles = r#"<w:style w:type="character" w:styleId="C"><w:rPr><w:i/></w:rPr></w:style>"#;
    let mut texts = texts(&filter(options), &document(&paragraph(runs), styles, ""));
    texts.retain(|text| !text.is_empty());
    texts.join("|")
}

#[test]
fn styles_and_colors_can_leave_text_out() {
    let runs = [
        run("", "plain"),
        run(r#"<w:rStyle w:val="C"/>"#, "style"),
        run(r#"<w:highlight w:val="yellow"/>"#, "highlight"),
        run(r#"<w:color w:val="FF0000"/>"#, "color"),
        run("<w:vanish/>", "hidden"),
    ];
    for (options, expected) in [
        (&[][..], ["plain", "style", "highlight", "color"].as_slice()),
        (
            &["bPreferenceTranslateWordHidden.b=true"],
            &["plain", "style", "highlight", "color", "hidden"],
        ),
        (
            &["tsExcludeWordStyles.i=1", "sss0=C"],
            &["plain", "highlight", "color"],
        ),
        (
            &[
                "bInExcludeMode.b=false",
                "tsExcludeWordStyles.i=1",
                "sss0=C",
            ],
            &["style"],
        ),
        (
            &["tsWordHighlightColors.i=1", "hlt0=yellow"],
            &["plain", "style", "color"],
        ),
        (
            &[
                "bInExcludeHighlightMode.b=false",
                "tsWordHighlightColors.i=1",
                "hlt0=yellow",
            ],
            &["highlight"],
        ),
        (
            &[
                "bPreferenceTranslateWordExcludeColors.b=true",
                "tsWordExcludedColors.i=1",
                "yyy0=FF0000",
            ],
            &["plain", "style", "highlight"],
        ),
        (
            &["tsWordExcludedColors.i=1", "yyy0=FF0000"],
            &["plain", "style", "highlight", "color"],
        ),
        // An option for Excel, which Okapi applies here as well.
        (
            &[
                "bPreferenceTranslateExcelExcludeColors.b=true",
                "tsExcelExcludedColors.i=1",
                "ccc0=FF0000",
            ],
            &["plain", "style", "highlight"],
        ),
    ] {
        let found = texts_with(options, &runs);
        let words = found.split(|c: char| !c.is_ascii_lowercase());
        let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
        assert_eq!(words, expected, "{options:?}");
    }
}

#[test]
fn tabs_breaks_and_hyphens_can_be_text() {
    let piece = |xml: &str| format!("<w:r>{xml}</w:r>");
    let [a, b] = ["a", "b"].map(|text| run("", text));
    let around = |xml: &str| paragraph(&[a.clone(), piece(xml), b.clone()]);
    for (options, xml, expected) in [
        (&[][..], "<w:tab/>", "a[1/]b"),
        (&["bPreferenceAddTabAsCharacter.b=true"], "<w:tab/>", "a\tb"),
        (
            &["bPreferenceAddLineSeparatorAsCharacter.b=true"],
            "<w:br/>",
            "a\nb",
        ),
        (
            &[
                "bPreferenceAddLineSeparatorAsCharacter.b=true",
                "sPreferenceLineSeparatorReplacement=\u{2028}",
            ],
            "<w:br/>",
            "a\u{2028}b",
        ),
        (
            &["bPreferenceReplaceNoBreakHyphenTag.b=true"],
            "<w:noBreakHyphen/>",
            "a-b",
        ),
        (&[], "<w:softHyphen/>", "a[1/]b"),
        (
            &["bPreferenceIgnoreSoftHyphenTag.b=true"],
            "<w:softHyphen/>",
            "ab",
        ),
    ] {
        let filter = filter(options);
        let file = document(&around(xml), "", "");
        assert_eq!(texts(&filter, &file), [expected], "{options:?}");
        // The character becomes the element again, but a hyphen can stay one.
        let merged = merge(&filter, &file, &[&expected.replace('a', "c")]);
        assert_eq!(merged.issues, [], "{options:?}");
        let is_back = merged.body().contains(xml);
        assert_eq!(is_back, !["a-b", "ab"].contains(&expected), "{options:?}");
        assert_eq!(texts(&filter, &merged.file), [expected.replace('a', "c")]);
    }
}

#[test]
fn fields_names_and_parts_can_be_chosen() {
    let mark = |kind: &str| format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#);
    let code = "<w:r><w:instrText>TOC x</w:instrText></w:r>".to_owned();
    let field = [
        mark("begin"),
        code,
        mark("separate"),
        run("", "field"),
        mark("end"),
    ];
    assert!(!texts_with(&[], &field).contains("field"));
    let fields = ["tsComplexFieldDefinitionsToExtract.i=1", "cfd0=TOC"];
    assert!(texts_with(&fields, &field).contains("field"));

    let picture = r#"<w:drawing><wp:docPr xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" name="name" descr="description"/></w:drawing>"#;
    let picture = [format!("<w:r>{picture}</w:r>")];
    for (options, expected) in [
        (&[][..], "name"),
        (&["translateWordGraphicName.b=false"], ""),
        (
            &["bPreferenceTranslateWordExcludeGraphicMetaData.b=true"],
            "",
        ),
        (
            &["translateWordGraphicDescription.b=true"],
            "name|description",
        ),
    ] {
        assert_eq!(texts_with(options, &picture), expected, "{options:?}");
    }

    // Those outside of the text have the options for PowerPoint.
    let picture = concat!(
        r#"<pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">"#,
        r#"<pic:nvPicPr><pic:cNvPr id="1" name="name" descr="description"/></pic:nvPicPr></pic:pic>"#
    );
    let file = document(picture, "", "");
    let options = |options: &[&str]| texts(&filter(options), &file);
    assert_eq!(options(&["translateWordGraphicName.b=false"]), ["name"]);
    let only_description = [
        "translatePowerpointGraphicName.b=false",
        "translatePowerpointGraphicDescription.b=true",
    ];
    assert_eq!(options(&only_description), ["description"]);

    let part = |name: &str| {
        format!(
            "<w:{name}{NAMESPACES}>{}</w:{name}>",
            paragraph(&[run("", name)])
        )
    };
    let names = ["header", "footer", "comments"];
    let parts = names.map(|name| {
        (
            format!("word/{name}.xml"),
            format!("{WORD}.{name}+xml"),
            part(name),
        )
    });
    let parts = parts
        .each_ref()
        .map(|(name, kind, xml)| (&**name, &**kind, &**xml));
    let file = document_with("", "", "<dc:title>title</dc:title>", &parts, "");
    for (option, left_out) in [
        (
            "bPreferenceTranslateWordHeadersFooters",
            &["header", "footer"][..],
        ),
        ("bPreferenceTranslateComments", &["comments"]),
        ("bPreferenceTranslateDocProperties", &["title"]),
        ("translateWordNumberingLevelText", &[]),
    ] {
        let found = texts(&filter(&[&format!("{option}.b=false")]), &file);
        let mut expected = vec!["title", "header", "footer", "comments"];
        expected.retain(|text| !left_out.contains(text));
        assert_eq!(found, expected, "{option}");
    }
}
