//! Translations in Word documents.

use okapi_core::{IssueKind, TranslatedUnit, Translations};
use okapi_openxml::{Package, PartEvent, WordFilter};

use super::fragments::fragment;
use super::{FIELD_CODE, document, field, paragraph, run, units};

pub struct Merged {
    pub file: Vec<u8>,
    pub issues: Vec<IssueKind>,
}

impl Merged {
    pub fn part(&self, name: &str) -> String {
        Package::new(&self.file).unwrap().read(name).unwrap().text
    }

    pub fn body(&self) -> String {
        let xml = self.part("word/document.xml");
        let start = xml.find("<w:body>").unwrap() + "<w:body>".len();
        xml[start..xml.find("</w:body>").unwrap()].to_owned()
    }
}

/// Merges `targets` for the first units of a file, from English to `language`.
fn merge_to(language: &str, file: &[u8], targets: &[&str]) -> Merged {
    merge_with(&WordFilter::new("en"), language, file, targets)
}

pub fn merge_with(filter: &WordFilter, language: &str, file: &[u8], targets: &[&str]) -> Merged {
    let package = Package::new(file).unwrap();
    let mut translations = Translations {
        source_language: Some("en".to_owned()),
        target_language: Some(language.to_owned()),
        ..Translations::default()
    };
    let mut targets = targets.iter();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let target = targets.next().map(|target| fragment(target, &unit.source));
            let source = unit.source.into_owned();
            let translated = TranslatedUnit { source, target };
            translations.units.insert(unit.id.to_string(), translated);
        }
    };
    filter.extract(&package, &mut sink).unwrap();
    assert_eq!(targets.next(), None);
    let (file, report) = filter.merge(&package, &translations).unwrap();
    let issues = report.issues.into_iter().map(|issue| issue.kind).collect();
    Merged { file, issues }
}

/// How the units of a file look, in the form of targets.
fn shown(file: &[u8]) -> Vec<String> {
    let units = units(file).unwrap().into_iter();
    units.map(|(_, text)| text).collect()
}

/// Merges `targets` and compares the body.
#[track_caller]
fn assert_merged(body: &str, targets: &[&str], expected: &str) {
    let merged = merge_to("pl", &document(body, "", ""), targets);
    assert_eq!(merged.body(), expected);
    assert_eq!(merged.issues, []);
}

#[test]
fn only_paragraphs_that_change_are_written_again() {
    let same = r#"<w:p  w:x='1'><w:r><w:t>o</w:t></w:r> <w:r><w:t>k</w:t></w:r></w:p >"#;
    let body = [
        same.to_owned(),
        "<!-- a --><w:p><w:pPr><w:jc/></w:pPr><w:r><w:t>one</w:t></w:r></w:p>".to_owned(),
        same.to_owned(),
    ];
    let expected = [
        same,
        "<!-- a --><w:p><w:pPr><w:jc/></w:pPr><w:r><w:t>jeden</w:t></w:r></w:p>",
        same,
    ];
    assert_merged(&body.concat(), &["ok", "jeden"], &expected.concat());

    let file = document(&body.concat(), "", "");
    assert_eq!(merge_to("pl", &file, &["ok", "one"]).file, file);
    assert_eq!(merge_to("pl", &file, &[]).file, file);
}

#[test]
fn codes_bring_their_formatting_along() {
    let runs = [
        run("<w:i/>", "a "),
        run("<w:b/>", "big"),
        run("<w:i/>", " one"),
    ];
    let expected = [run("<w:b/>", "duży"), run("<w:i/>", "x")];
    let merged = merge_to(
        "pl",
        &document(&paragraph(&runs), "", ""),
        &["[1]duży[/1]x"],
    );
    assert_eq!(merged.body(), paragraph(&expected));
    assert_eq!(merged.issues, []);
}

#[test]
fn spaces_line_breaks_and_tabs_are_kept() {
    let expected = concat!(
        r#"<w:p><w:r><w:t xml:space="preserve">a &amp; </w:t>"#,
        "<w:br/><w:t>&lt;b&gt;</w:t><w:tab/><w:t>c</w:t></w:r></w:p>"
    );
    let body = "<w:p><w:r><w:t>x</w:t></w:r></w:p>";
    assert_merged(body, &["a & \n<b>\tc"], expected);
}

#[test]
fn links_keep_what_they_point_to() {
    let link = |text: &str| format!(r#"<w:hyperlink r="7">{}</w:hyperlink>"#, run("", text));
    let body = paragraph(&[run("", "see "), link("here"), run("", " now")]);
    let start = r#"<w:r><w:rPr></w:rPr><w:t xml:space="preserve">"#;
    let expected = paragraph(&[link("tu"), format!("{start} patrz</w:t></w:r>")]);
    assert_merged(&body, &["[1]tu[/1] patrz"], &expected);
}

#[test]
fn tracked_changes_are_accepted_where_the_text_changes() {
    let inserted = format!("<w:ins>{}</w:ins>", run("", "new"));
    let deleted = "<w:del><w:r><w:delText>old</w:delText></w:r></w:del>".to_owned();
    let body = paragraph(&[inserted, deleted]);
    let expected = paragraph(&[run("", "nowe")]);
    assert_merged(&body.repeat(2), &["new", "nowe"], &(body + &expected));
}

const DELETED_END: &str = "<w:pPr><w:rPr><w:del/></w:rPr></w:pPr>";

#[test]
fn joined_paragraphs_become_one_with_text() {
    let first = format!("<w:p>{DELETED_END}{}</w:p>", run("", "an "));
    let second = paragraph(&[run("", "okapi")]);
    let expected = format!("<w:p>{DELETED_END}</w:p>{}", paragraph(&[run("", "x")]));
    assert_merged(&(first.clone() + &second), &["x"], &expected);
    // An empty element has to get two tags.
    let expected = format!("<w:p>{DELETED_END}</w:p>{}", paragraph(&[run("", "x")]));
    assert_merged(&(first + "<w:p/>"), &["x"], &expected);
}

#[test]
fn a_link_can_end_in_the_next_paragraph() {
    let link = [field("begin"), FIELD_CODE.to_owned(), field("separate")].concat();
    let end = field("end");
    let first = |text: &str| run("", text) + &link;
    let body = [
        paragraph(&[first("one")]),
        paragraph(&[end.clone(), run("", "two")]),
    ];
    let changed_first = [
        paragraph(&[first("1"), end.clone()]),
        paragraph(&[run("", "two")]),
    ];
    assert_merged(&body.concat(), &["1[1/]", "two"], &changed_first.concat());
    let changed_second = [body[0].clone(), paragraph(&[end.clone(), run("", "2")])];
    assert_merged(&body.concat(), &["one[1/]", "2"], &changed_second.concat());
    let changed_both = [paragraph(&[first("1"), end]), paragraph(&[run("", "2")])];
    assert_merged(&body.concat(), &["1[1/]", "2"], &changed_both.concat());
}

/// The copy for older programs would keep the old text.
#[test]
fn text_boxes_lose_their_copy() {
    let mc = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
    let body = |inside: &str, fallback: &str| {
        let choice = format!("<mc:Choice><w:txbxContent>{inside}</w:txbxContent></mc:Choice>");
        let both = format!("<mc:AlternateContent {mc}>{choice}{fallback}</mc:AlternateContent>");
        paragraph(&[format!("<w:r>{both}</w:r>"), run("", "outside")])
    };
    let inside = paragraph(&[run("", "inside")]);
    let fallback = format!("<mc:Fallback>{inside}</mc:Fallback>");
    let old = body(&inside, &fallback);
    let changed = paragraph(&[run("", "wewnątrz")]);
    assert_merged(&old, &["outside", "wewnątrz"], &body(&changed, ""));
    let outside = old.replace("outside", "na zewnątrz");
    assert_merged(&old, &["na zewnątrz", "inside"], &outside);
}

#[test]
fn codes_that_do_not_fit_go_back_to_their_place() {
    let link = format!("<w:hyperlink>{}</w:hyperlink>", run("", "b"));
    let body = paragraph(&[run("", "a"), link.clone(), run("", "c")]);
    let merged = merge_to("pl", &document(&body, "", ""), &["x[/1]y[1]z"]);
    let text = run("", "xyz");
    let empty = "<w:hyperlink></w:hyperlink>".to_owned();
    assert_eq!(merged.body(), paragraph(&[text, empty]));
    assert_eq!(merged.issues, [IssueKind::MisplacedCodes]);
}

#[test]
fn a_paragraph_that_ends_in_a_text_box_keeps_what_leads_there() {
    // The text next to the box makes the first paragraph go on into it.
    let body = |a: &str, b: &str, c: &str| {
        let start = r#"<w:pict><v:rect xmlns:v="urn:schemas-microsoft-com:vml">"#;
        let shape = format!("{start}{b}<v:textbox><w:txbxContent><w:p>{c}</w:p>");
        let end = "</w:txbxContent></v:textbox></v:rect></w:pict></w:r></w:p>";
        format!("<w:p><w:r>{a}{shape}{end}")
    };
    let text = |text| format!("<w:t>{text}</w:t>");
    let run = |text| format!("<w:r><w:t>{text}</w:t></w:r>");
    let file = document(&body(&text("a"), &run("b"), &run("c")), "", "");
    let merged = merge_to("pl", &file, &["x[1/]y[2/]z"]);
    assert_eq!(merged.body(), body(&text("x"), &run("y"), &run("z")));
    assert_eq!(merged.issues, []);
    let merged = merge_to("pl", &file, &["xyz"]);
    assert_eq!(merged.body(), body(&text("xyz"), "<w:r></w:r>", ""));
    let missing = [1, 2].map(|id| IssueKind::MissingCode(id.to_string()));
    assert_eq!(merged.issues[..2], missing);
    assert_eq!(merged.issues[2..], [IssueKind::MisplacedCodes]);
}

#[test]
fn elements_stay_where_their_prefixes_are_known() {
    let body = |a: &str, b: &str| {
        let link = format!("{b}<w:pict><z:shape/></w:pict></w:r></w:hyperlink>");
        format!(r#"<w:p>{a}<w:hyperlink xmlns:z="urn:z"><w:r>{link}</w:p>"#)
    };
    let a = |text| format!("<w:r><w:t>{text}</w:t></w:r>");
    let file = document(&body(&a("a"), "<w:t>b</w:t>"), "", "");
    let merged = merge_to("pl", &file, &["x[1]y[2/][/1]"]);
    assert_eq!(merged.body(), body(&a("x"), "<w:t>y</w:t>"));
    assert_eq!(merged.issues, []);
    let merged = merge_to("pl", &file, &["x[2/][1]y[/1]"]);
    assert_eq!(merged.body(), body(&a("xy"), ""));
    assert_eq!(merged.issues, [IssueKind::MisplacedCodes]);
}

/// Accepting the move joins the paragraphs.
#[test]
fn text_that_was_moved_away_goes() {
    let start = r#"<w:moveFromRangeStart w:id="1" w:name="m"/>"#.to_owned();
    let end = r#"<w:moveFromRangeEnd w:id="1"/>"#.to_owned();
    let body = [
        paragraph(&[run("", "one"), start, run("", "two")]),
        paragraph(&[run("", "x"), end, run("", "three")]),
    ];
    assert_merged(&body.concat(), &["1, 3"], &paragraph(&[run("", "1, 3")]));
}

#[test]
fn text_in_impossible_places_stays_as_it_is() {
    let body = "<w:p><w:r><w:t><w:r><w:t>a</w:t></w:r></w:t></w:r></w:p>";
    let file = document(body, "", "");
    let merged = merge_to("pl", &file, &["b"]);
    assert_eq!(merged.issues, [IssueKind::NotWritten]);
    assert_eq!(merged.file, file);
}

const FORMULAS: &str = r#"xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math""#;

#[test]
fn a_formula_stays_between_joined_paragraphs() {
    let deleted = "<w:pPr><w:rPr><w:del/></w:rPr></w:pPr>";
    let properties = "<w:pPr><w:jc/></w:pPr>";
    let formula = |properties: &str| {
        let run = format!("<m:r>{properties}<m:t>x</m:t></m:r>");
        format!("<m:oMath {FORMULAS}>{run}</m:oMath>")
    };
    let empty = format!("<w:p>{deleted}</w:p>");
    let (one, two) = (run("", "one"), run("", "two"));
    let italic = formula("<w:rPr><w:i/></w:rPr>");
    let body = format!("<w:p>{deleted}{one}</w:p><w:p>{properties}{italic}{two}</w:p>");
    let expected = format!(
        "{empty}<w:p>{properties}{}{italic}{}</w:p>",
        run("", "1"),
        run("", "2")
    );
    let merged = merge_to("pl", &document(&body, "", ""), &["1[1/]2"]);
    assert_eq!(merged.body(), expected);
    assert_eq!(merged.issues, []);
    // Here, no code says where the formula is.
    let plain = formula("");
    let body = format!("<w:p>{deleted}{one}</w:p><w:p>{properties}{plain}{two}</w:p>");
    let merged = merge_to("pl", &document(&body, "", ""), &["1, 2"]);
    let text = run("", "1, 2");
    let expected = format!("{empty}<w:p>{properties}{plain}{text}</w:p>");
    assert_eq!(merged.body(), expected);
    assert_eq!(merged.issues, [IssueKind::MisplacedCodes]);
}

#[test]
fn formulas_have_text_of_their_own() {
    let body = |text: &str| {
        let mark = |kind| format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#);
        let code = "<w:instrText>HYPERLINK</w:instrText>";
        let start = format!("{}{code}{}", mark("begin"), mark("separate"));
        let formula = format!("<m:oMath {FORMULAS}><m:r>{text}</m:r></m:oMath>");
        format!(
            "<w:p><w:r>{start}</w:r>{formula}<w:r>{}</w:r></w:p>",
            mark("end")
        )
    };
    let expected = body("<m:t>a</m:t><w:br/><m:t>b</m:t>");
    assert_merged(&body("<m:t>x</m:t>"), &["[1/]a\nb[2/]"], &expected);
}

#[test]
fn runs_in_drawings_have_one_text() {
    let run = |text: &str| format!("<a:r><a:rPr/>{text}</a:r>");
    let text = |text: &str| run(&format!("<a:t>{text}</a:t>"));
    let body = |runs: &[String]| format!("<a:p>{}</a:p>", runs.concat());
    let bold = "<a:r><a:rPr b=\"1\"/><a:t>b</a:t></a:r>".to_owned();
    let old = body(&[text("a"), bold]);
    let new = body(&[text("x"), text("y")]);
    assert_merged(&old, &["x[1][/1]y"], &new);
    let line = "<a:br><a:rPr/></a:br>".to_owned();
    let new = body(&[line.clone(), text("x"), line]);
    assert_merged(&body(&[text("a")]), &["\nx\n"], &new);
}

#[test]
fn bookmarks_stay_without_the_code_after_them() {
    let start = r#"<w:bookmarkStart w:id="1" w:name="_GoBack"/>"#.to_owned();
    let end = r#"<w:bookmarkEnd w:id="1"/>"#.to_owned();
    let bold = run("<w:b/>", "b");
    let body = paragraph(&[run("", "a"), start.clone(), end.clone(), bold]);
    let merged = merge_to("pl", &document(&body, "", ""), &["xy"]);
    assert_eq!(merged.body(), paragraph(&[run("", "xy"), start, end]));
}

#[test]
fn characters_that_xml_forbids_are_left_out() {
    let picture = |name: &str| format!(r#"<w:r><w:pict><w:docPr name="{name}"/></w:pict></w:r>"#);
    let body = |a: &str, name: &str| paragraph(&[run("", a), picture(name)]);
    let file = document(&body("a", "b"), "", "");
    let merged = merge_to("pl", &file, &["x\u{1}\u{ffff}y[1/]", "\u{c}z"]);
    assert_eq!(merged.body(), body("xy", "z"));
    assert_eq!(merged.issues, [(); 2].map(|()| IssueKind::LostCharacters));
}

#[test]
fn a_large_code_cannot_be_repeated_often() {
    let picture = format!("<w:pict>{}</w:pict>", "<w:x/>".repeat(100_000));
    let body = paragraph(&[run("", "a"), format!("<w:r>{picture}</w:r>")]);
    let file = document(&body, "", "");
    let package = Package::new(&file).unwrap();
    let filter = WordFilter::new("en");
    let mut translations = Translations::default();
    let mut sink = |event: PartEvent<'_>| {
        if let PartEvent::TextUnit(unit) = event {
            let target = Some(fragment(&"b[1/]".repeat(10_000), &unit.source));
            let source = unit.source.into_owned();
            let translated = TranslatedUnit { source, target };
            translations.units.insert(unit.id.to_string(), translated);
        }
    };
    filter.extract(&package, &mut sink).unwrap();
    let start = std::time::Instant::now();
    assert!(filter.merge(&package, &translations).is_err());
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn names_and_properties_are_translated() {
    let picture = |text: &str| {
        let name = r#"<wp:docPr xmlns:wp="urn:wp" id="1" name="Picture 1""#;
        paragraph(&[format!(
            r#"<w:r><w:drawing>{name} descr="{text}"/></w:drawing></w:r>"#
        )])
    };
    let properties = "<dc:title>a &amp; b</dc:title><dc:subject><![CDATA[c]]></dc:subject>";
    let file = document(&picture("x"), "", properties);
    let texts: Vec<_> = super::units(&file).unwrap();
    assert_eq!(texts.len(), 4, "{texts:?}");
    let merged = merge_to("pl", &file, &["", "Obraz \"1\"", "c & d", "]]>"]);
    let expected = picture("x").replace("Picture 1", "Obraz &quot;1&quot;");
    assert_eq!(merged.body(), expected);
    let properties = "<dc:title>c &amp; d</dc:title>";
    let core = merged.part("docProps/core.xml");
    assert!(core.contains(properties), "{core}");
    assert!(core.contains("<![CDATA[]]]]><![CDATA[>]]>"), "{core}");
}

#[test]
fn the_language_changes_with_the_text() {
    let language = |values: [&str; 3]| {
        let [val, east_asian, complex] = values;
        format!(r#"<w:lang w:val="{val}" w:eastAsia="{east_asian}" w:bidi="{complex}"/>"#)
    };
    let body = |values| paragraph(&[run(&language(values), "a")]);
    let old = ["en-US", "en-US", "ar-SA"];
    for (target, new) in [
        ("pl", ["pl", "pl", "ar-SA"]),
        ("pl_pl", ["pl-PL", "pl-PL", "ar-SA"]),
        ("en", ["en-US", "en-US", "ar-SA"]),
        ("ja", ["ja", "ja", "ar-SA"]),
        ("th", ["th", "th", "th"]),
        ("\"/>", old),
    ] {
        let styles = format!(
            "<w:rPrDefault><w:rPr>{}</w:rPr></w:rPrDefault>",
            language(old)
        );
        let merged = merge_to(target, &document(&body(old), &styles, ""), &[]);
        assert_eq!(merged.body(), body(new));
        assert!(merged.part("word/styles.xml").contains(&language(new)));
    }
    // From Arabic or Japanese, the language of the text is not that of Latin letters.
    let old = ["en-US", "ja-JP", "ar-SA"];
    let file = document(&body(old), "", "");
    let package = Package::new(&file).unwrap();
    for (source, target, new) in [
        ("ar", "pl", ["pl", "ja-JP", "ar-SA"]),
        ("ja", "pl", ["pl", "ja-JP", "ar-SA"]),
        ("ar", "he", ["en-US", "ja-JP", "he"]),
        ("en", "pl", ["pl", "ja-JP", "ar-SA"]),
        ("fr", "pl", old),
    ] {
        let translations = Translations {
            source_language: Some(source.to_owned()),
            target_language: Some(target.to_owned()),
            ..Translations::default()
        };
        let filter = WordFilter::new(source);
        let (file, _) = filter.merge(&package, &translations).unwrap();
        let issues = Vec::new();
        assert_eq!(Merged { file, issues }.body(), body(new));
    }
    let quote = |language: &str| paragraph(&[run(&format!("<w:lang {language}/>"), "a")]);
    assert_eq!(
        merge_to("pl", &document(&quote(r#"w:val="fr-FR""#), "", ""), &[]).body(),
        quote(r#"w:val="fr-FR""#)
    );
    let merged = merge_to("ja", &document(&quote(r#"w:val="en-US""#), "", ""), &[]);
    assert_eq!(merged.body(), quote(r#"w:eastAsia="ja" w:val="ja""#));
}

#[test]
fn the_direction_changes_with_the_language() {
    let bold = r#"<w:b/><w:sz w:val="20"/><w:u/>"#;
    let body = [
        "<w:p><w:pPr><w:pStyle/><w:jc/></w:pPr>",
        &run(bold, "a"),
        "</w:p><w:p><w:pPr/><w:r><w:t>b</w:t></w:r></w:p>",
        "<w:tbl><w:tblPr><w:tblStyle/><w:tblW/></w:tblPr><w:tr><w:tc>",
        "<w:p><w:r><w:t>c</w:t></w:r></w:p></w:tc></w:tr></w:tbl>",
        r#"<w:p><w:pPr><w:bidi w:val="0"/></w:pPr><w:r><w:t>d</w:t></w:r></w:p>"#,
        r#"<a:p><a:pPr algn="l"/><a:r><a:t>e</a:t></a:r></a:p>"#,
        r#"<w:p/><w:p x="1" /><w:p></w:p><a:p/>"#,
    ];
    let bold = r#"<w:b/><w:bCs/><w:sz w:val="20"/><w:szCs w:val="20"/><w:u/><w:rtl/>"#;
    let expected = [
        "<w:p><w:pPr><w:pStyle/><w:bidi/><w:jc/></w:pPr>",
        &run(bold, "א"),
        "</w:p><w:p><w:pPr><w:bidi/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>ב</w:t></w:r></w:p>",
        "<w:tbl><w:tblPr><w:tblStyle/><w:bidiVisual/><w:tblW/></w:tblPr><w:tr><w:tc>",
        "<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>c</w:t></w:r></w:p></w:tc></w:tr></w:tbl>",
        "<w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>d</w:t></w:r></w:p>",
        r#"<a:p><a:pPr rtl="1" algn="r"/><a:r><a:t>e</a:t></a:r></a:p>"#,
        r#"<w:p><w:pPr><w:bidi/></w:pPr></w:p><w:p x="1" ><w:pPr><w:bidi/></w:pPr></w:p>"#,
        r#"<w:p><w:pPr><w:bidi/></w:pPr></w:p><a:p><a:pPr rtl="1"/></a:p>"#,
    ];
    let styles = "<w:style><w:rPr><w:i/></w:rPr></w:style>";
    let merged = merge_to("he", &document(&body.concat(), styles, ""), &["א", "ב"]);
    assert_eq!(merged.body(), expected.concat());
    assert_eq!(merged.issues, []);
    let styles = merged.part("word/styles.xml");
    assert!(styles.contains("<w:i/><w:iCs/>"), "{styles}");
}

#[test]
fn changes_inside_of_changes_do_no_harm() {
    // Where languages cannot be, inside of what goes.
    let language = r#"<w:lang w:val="he"/>"#;
    let text = run("", "a");
    let body = format!("<w:p><w:pPr><w:bidi>{language}</w:bidi></w:pPr>{text}</w:p>");
    let styles = format!("<w:style><w:rPr><w:rtl>{language}</w:rtl></w:rPr></w:style>");
    let file = document(&body, &styles, "");
    let package = Package::new(&file).unwrap();
    let translations = Translations {
        source_language: Some("he".to_owned()),
        target_language: Some("en".to_owned()),
        ..Translations::default()
    };
    let filter = WordFilter::new("he");
    let (file, _) = filter.merge(&package, &translations).unwrap();
    let merged = Merged {
        file,
        issues: Vec::new(),
    };
    assert_eq!(merged.body(), format!("<w:p><w:pPr></w:pPr>{text}</w:p>"));
    let styles = merged.part("word/styles.xml");
    assert!(styles.contains("<w:style><w:rPr></w:rPr></w:style>"));

    // What is added next to something that goes stays.
    let styles = "<w:style><w:rPr><w:rtl/><w:bCs/></w:rPr></w:style>";
    let file = document(&paragraph(&[]), styles, "");
    let package = Package::new(&file).unwrap();
    let (file, _) = filter.merge(&package, &translations).unwrap();
    let styles = Package::new(&file).unwrap().read("word/styles.xml");
    assert!(
        styles
            .unwrap()
            .text
            .contains("<w:rPr><w:b/><w:bCs/></w:rPr>")
    );

    // A copy for older programs that comes first and is read as well.
    let mc = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
    let body = |copy: &str, text: &str| {
        let text_box = format!(
            "<w:txbxContent>{}</w:txbxContent>",
            paragraph(&[run("", text)])
        );
        let choice = format!("<mc:Choice><w:r>{text_box}</w:r></mc:Choice>");
        let both = format!("{copy}{choice}");
        paragraph(&[format!(
            "<mc:AlternateContent {mc}>{both}</mc:AlternateContent>"
        )])
    };
    let copy = |text: &str| {
        let text_box = format!(
            "<w:txbxContent>{}</w:txbxContent>",
            paragraph(&[run("", text)])
        );
        format!("<mc:Fallback><w:r>{text_box}</w:r></mc:Fallback>")
    };
    let old = body(&copy("a"), "b");
    let outer = "";
    assert_merged(&old, &[outer, "x", "y"], &body(&copy("x"), "y"));
    assert_merged(&old, &[outer, "x", "b"], &body(&copy("x"), "b"));
}

#[test]
fn text_is_not_lost_where_there_was_none() {
    let inner = paragraph(&[run("", "box")]);
    let text_box = format!("<w:r><w:txbxContent>{inner}</w:txbxContent></w:r>");
    let link = format!("<w:hyperlink>{text_box}</w:hyperlink>");
    let file = document(&paragraph(std::slice::from_ref(&link)), "", "");
    let merged = merge_to("pl", &file, &["x[/1][2/][1]"]);
    let expected = paragraph(&[link, "<w:r><w:t>x</w:t></w:r>".to_owned()]);
    assert_eq!(merged.body(), expected);
    assert_eq!(merged.issues, [IssueKind::MisplacedCodes]);
}

#[test]
fn the_end_of_a_field_from_before_stays() {
    let end = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#.to_owned();
    let body = paragraph(&[run("", "a"), end.clone(), run("", "b")]);
    let merged = merge_to("pl", &document(&body, "", ""), &["xy"]);
    let expected = body.replace("a</w:t></w:r><w:r>", "xy</w:t>");
    assert_eq!(merged.body(), expected.replace(&run("", "b"), ""));
    let issues = [
        IssueKind::MissingCode("1".to_owned()),
        IssueKind::MisplacedCodes,
    ];
    assert_eq!(merged.issues, issues);
}

#[test]
fn properties_keep_their_prefixes_and_places() {
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let body = |paragraph: &str, run: &str, text: &str| {
        let run = format!("<r>{run}<t>{text}</t></r>");
        format!(r#"<p xmlns="{w}">{paragraph}{run}</p>"#)
    };
    let tag = |name: &str| format!(r#"<x:{name} xmlns:x="{w}""#);
    let old = body(&(tag("pPr") + "/>"), &(tag("rPr") + "/>"), "a");
    let paragraph_properties = tag("pPr") + "><x:bidi/></x:pPr>";
    let run_properties = tag("rPr") + "><x:rtl/></x:rPr>";
    let merged = merge_to("he", &document(&old, "", ""), &["b"]);
    let expected = body(&paragraph_properties, &run_properties, "b");
    assert_eq!(merged.body(), expected);

    let mark = r#"<w:bookmarkStart w:id="0" w:name="b"/>"#;
    let table = |direction: &str| {
        let properties = format!("<w:tblPr>{direction}<w:tblW/></w:tblPr>");
        format!("<w:tbl>{mark}{properties}<w:tr><w:tc></w:tc></w:tr></w:tbl>")
    };
    let merged = merge_to("he", &document(&table(""), "", ""), &[]);
    assert_eq!(merged.body(), table("<w:bidiVisual/>"));
}

#[test]
fn fonts_have_a_prefix_even_if_runs_have_none() {
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let body = |runs: &str| format!(r#"<p xmlns="{w}">{runs}</p>"#);
    let fonts = r#"rFonts w:hAnsi="B"/>"#;
    let old = format!("<r><t>a</t></r><r><w:rPr><w:{fonts}</w:rPr><t>é</t></r>");
    let new = format!("<r><rPr><{fonts}</rPr><t>b</t></r>");
    assert_merged(&body(&old), &["b"], &body(&new));
}

#[test]
fn a_property_is_not_written_outside_of_its_element() {
    let properties = "\n<dc:title/>\n<dc:creator>a</dc:creator>";
    let file = document(&paragraph(&[run("", "a")]), "", properties);
    let merged = merge_to("pl", &file, &["a", "a", "x"]);
    assert_eq!(merged.issues, [IssueKind::NotWritten]);
    assert!(merged.part("docProps/core.xml").contains(properties));
}

/// A link field with something in its result.
fn link_field(result: &str) -> String {
    let mark = |kind| format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#);
    let code = "<w:r><w:instrText>HYPERLINK</w:instrText></w:r>";
    let start = mark("begin") + code + &mark("separate");
    start + result + &mark("end")
}

#[test]
fn text_in_a_link_field_has_the_direction_of_its_language() {
    let plain = "<w:r><w:t>a</w:t></w:r>";
    let marked = "<w:r><w:rPr><w:rtl/></w:rPr><w:t>ב</w:t></w:r>";
    let body = paragraph(&[link_field(plain)]);
    let merged = merge_to("he", &document(&body, "", ""), &["[1/]ב[2/]"]);
    let merged = merged.body();
    assert!(merged.contains(marked), "{merged}");
    let body = paragraph(&[link_field(&run(r#"<w:b/><w:rtl w:val="0"/>"#, "a"))]);
    let merged = merge_to("he", &document(&body, "", ""), &["[1/]ב[2/]"]);
    let merged = merged.body();
    assert!(
        merged.contains(&run("<w:b/><w:bCs/><w:rtl/>", "ב")),
        "{merged}"
    );
}

#[test]
fn both_ends_of_a_pair_are_one_issue() {
    let bold = |text: &str| run("<w:b/>", text);
    let body = paragraph(&[run("", "a"), bold("b"), run("", "c"), bold("d")]);
    let merged = merge_to("pl", &document(&body, "", ""), &["x[2]y[/2][2]z[/2]"]);
    let expected = [
        IssueKind::RepeatedCode("2".to_owned()),
        IssueKind::MissingCode("1".to_owned()),
    ];
    assert_eq!(merged.issues, expected);
}

#[test]
fn a_field_can_go() {
    let bold = run("<w:b/>", "d");
    let start = link_field(&run("", "b"));
    let body = paragraph(&[run("", "a"), start, run("", "c"), bold]);
    let (one, last) = body.split_once(&run("", "b")).unwrap();
    // Its result goes on in the next paragraph.
    let body = format!("{one}{}</w:p><w:p>{}{last}", run("", "b"), run("", "e"));
    let merged = merge_to("pl", &document(&body, "", ""), &["x[4]y[/4]"]);
    let missing = [1, 2, 3].map(|id| IssueKind::MissingCode(id.to_string()));
    assert_eq!(merged.issues, missing);
    assert!(!merged.body().contains("fldChar"));
}

#[test]
fn empty_text_in_a_drawing_stays() {
    let empty = "<a:p><a:r><a:rPr/><a:t></a:t></a:r></a:p>";
    let drawing = format!("<w:r><w:drawing>{empty}</w:drawing></w:r>");
    let result = run("", "a") + &drawing;
    let body = paragraph(&[link_field(&result)]);
    let merged = merge_to("pl", &document(&body, "", ""), &["[1/]b[2/][3/]"]);
    assert_eq!(merged.issues, []);
    assert!(merged.body().contains(empty), "{}", merged.body());
}

#[test]
fn a_text_box_moves_with_the_end_of_a_link() {
    let mark = |kind| format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#);
    let code = "<w:instrText>HYPERLINK</w:instrText>";
    let start = format!("<w:r>{}{code}{}</w:r>", mark("begin"), mark("separate"));
    let last = |text: &str| {
        let inner = paragraph(&[run("", text)]);
        let end = mark("end");
        format!("<w:r>{end}<w:txbxContent>{inner}</w:txbxContent></w:r>")
    };
    let body = paragraph(&[run("", "one"), start.clone()]);
    let language = |language: &str| format!(r#"<w:rPr><w:lang w:val="{language}"/></w:rPr>"#);
    let last =
        |of: &str, text: &str| last(text).replacen("<w:r>", &format!("<w:r>{}", language(of)), 1);
    let body = body + &paragraph(&[last("en", "box"), run("", "two")]);
    let file = document(&body, "", "");
    for two in ["two", "TWO"] {
        let merged = merge_to("pl", &file, &["ONE[1/]", "BOX", two]);
        let first = paragraph(&[run("", "ONE"), start.clone(), last("pl", "BOX")]);
        assert_eq!(merged.body(), first + &paragraph(&[run("", two)]));
        assert_eq!(merged.issues, []);
    }
    let merged = merge_to("pl", &file, &["one[1/]", "BOX", "TWO"]);
    let first = paragraph(&[run("", "one"), start]);
    let second = paragraph(&[last("pl", "BOX"), run("", "TWO")]);
    assert_eq!(merged.body(), first + &second);
}

#[test]
fn runs_can_be_in_a_choice() {
    let mc = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
    let body = |runs: &[String]| {
        let choice = format!("<mc:Choice>{}</mc:Choice>", runs.concat());
        paragraph(&[format!(
            "<mc:AlternateContent {mc}>{choice}</mc:AlternateContent>"
        )])
    };
    let old = body(&[run("", "a"), run("<w:b/>", "b")]);
    let new = body(&[run("", "x"), run("<w:b/>", "y"), run("", "z")]);
    assert_merged(&old, &["x[1]y[/1]z"], &new);
}

#[test]
fn a_copy_with_translations_of_its_own_stays() {
    let mc = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
    let text_box = |texts: &[&str]| {
        let texts: String = texts
            .iter()
            .map(|text| paragraph(&[run("", text)]))
            .collect();
        format!("<w:r><w:txbxContent>{texts}</w:txbxContent></w:r>")
    };
    let body = |choice: &str, copy: &str| {
        let both = format!("<mc:Choice>{choice}</mc:Choice>{copy}");
        paragraph(&[format!(
            "<mc:AlternateContent {mc}>{both}</mc:AlternateContent>"
        )])
    };
    let copy = format!("<mc:Fallback>{}</mc:Fallback>", text_box(&["b", "c"]));
    let old =
        paragraph(&[run("", "k")]).replace("</w:p>", "") + &body(&text_box(&["a"]), &copy)[5..];
    assert_eq!(shown(&document(&old, "", ""))[1..], ["a", "b", "c"]);
    for (outer, new_outer) in [("k", "k"), ("k", "K")] {
        let target = shown(&document(&old, "", ""))[0].replace(outer, new_outer);
        let new = old.replace(">k<", &format!(">{new_outer}<"));
        let new = new.replace(">a<", ">x<").replace(">b<", ">y<");
        assert_merged(&old, &[&target, "x", "y", "c"], &new);
    }
}

#[test]
fn a_run_in_a_drawing_has_text_even_if_it_goes() {
    let body = |text: &str| format!("<a:p><a:r><a:rPr/>{text}</a:r></a:p>");
    let new = body("<a:ext/><a:t/>");
    assert_merged(&body("<a:t>a</a:t><a:ext/>"), &["[1/]"], &new);
}

/// Not of the first run in the link, which can be hidden.
#[test]
fn text_in_a_link_has_the_formatting_of_its_own_run() {
    let link = |runs: &[String]| format!("<w:hyperlink>{}</w:hyperlink>", runs.concat());
    let hidden = run("<w:vanish/>", "secret");
    let old = paragraph(&[link(&[hidden.clone(), run("", "visible")])]);
    let new = paragraph(&[link(&[hidden.clone(), run("", "WIDOCZNE")])]);
    let texts = shown(&document(&old, "", ""));
    let target = texts[0].replace("visible", "WIDOCZNE");
    assert_merged(&old, &[&target], &new);
    let old = paragraph(&[
        run("", "out"),
        link(&[run("<w:b/>", "bold"), run("", "plain")]),
    ]);
    let texts = shown(&document(&old, "", ""));
    let target = texts[0].replace("plain", "PLAIN");
    assert_merged(&old, &[&target], &old.replace("plain", "PLAIN"));
    // The same without a link.
    let old = paragraph(&[hidden, run("", "visible")]);
    let texts = shown(&document(&old, "", ""));
    let target = texts[0].replace("visible", "WIDOCZNE");
    assert_merged(&old, &[&target], &old.replace("visible", "WIDOCZNE"));
}

/// Each of them ends in the first run of the next paragraph.
#[test]
fn links_over_three_paragraphs_stay_as_they_are() {
    let mark = |kind| format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#);
    let code = "<w:instrText>HYPERLINK</w:instrText>";
    let start = format!("{}{code}{}", mark("begin"), mark("separate"));
    let end = mark("end");
    let body = [
        paragraph(&[run("", "one"), format!("<w:r>{start}</w:r>")]),
        paragraph(&[format!("<w:r>{end}{start}</w:r>"), run("", "two")]),
        paragraph(&[format!("<w:r>{end}</w:r>"), run("", "three")]),
    ]
    .concat();
    let file = document(&body, "", "");
    let texts = shown(&file);
    let targets: Vec<String> = texts.iter().map(|text| text.to_uppercase()).collect();
    let targets: Vec<&str> = targets.iter().map(String::as_str).collect();
    let merged = merge_to("pl", &file, &targets);
    assert!(merged.issues.contains(&IssueKind::NotWritten));
    let body = merged.body();
    for name in ["<w:p>", "</w:p>", "<w:r>", "</w:r>", "fldChar "] {
        let count = |text: &str| text.matches(name).count();
        assert_eq!(count(&body), count(&file_body(&file)), "{name} in {body}");
    }
    assert_eq!(shown(&merged.file).len(), texts.len());
}

fn file_body(file: &[u8]) -> String {
    let file = file.to_vec();
    let issues = Vec::new();
    Merged { file, issues }.body()
}

/// A paragraph in a text box takes a run from the next one, with another text box in it.
#[test]
fn paragraphs_in_a_text_box_take_runs_from_the_next_ones() {
    let mark = |kind| format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#);
    let code = "<w:instrText>HYPERLINK</w:instrText>";
    let start = format!("<w:r>{}{code}{}</w:r>", mark("begin"), mark("separate"));
    let text_box = |inside: &str| format!("<w:txbxContent>{inside}</w:txbxContent>");
    let last = |language: &str, text: &str| {
        let language = format!(r#"<w:rPr><w:lang w:val="{language}"/></w:rPr>"#);
        let inner = text_box(&paragraph(&[run("", text)]));
        format!("<w:r>{language}{}{inner}</w:r>", mark("end"))
    };
    let outer =
        |inside: &str| paragraph(&[format!("<w:r>{}</w:r>", text_box(inside)), run("", "outer")]);
    let old = paragraph(&[run("", "one"), start.clone()])
        + &paragraph(&[last("en", "box"), run("", "two")]);
    let new = paragraph(&[run("", "ONE"), start, last("pl", "BOX")]);
    let file = document(&outer(&old), "", "");
    assert_eq!(shown(&file), ["outer", "one[1/]", "box", "two"]);
    for two in ["two", "TWO"] {
        let merged = merge_to("pl", &file, &["outer", "ONE[1/]", "BOX", two]);
        assert_eq!(merged.issues, []);
        let new = new.clone() + &paragraph(&[run("", two)]);
        assert_eq!(merged.body(), outer(&new));
    }
}

#[test]
fn runs_of_a_drawing_in_a_link_field_have_one_text() {
    let mark = |kind| format!(r#"<a:r><a:t/><w:fldChar w:fldCharType="{kind}"/></a:r>"#);
    let code = "<a:r><w:instrText>HYPERLINK</w:instrText><a:t/></a:r>";
    let start = mark("begin") + code + &mark("separate");
    let of = |text: &str| format!("<a:r><a:rPr b=\"1\"/>{text}</a:r>");
    let body = |runs: &[String]| {
        let runs = runs.concat();
        format!("<a:p>{start}{runs}{}</a:p>", mark("end"))
    };
    let old = body(&[of("<a:t>X</a:t>")]);
    let texts = shown(&document(&old, "", ""));
    let target = |text: &str| texts[0].replace('X', text);
    let empty = body(&[of("<a:t/>")]);
    assert_merged(&old, &[&target("")], &empty);
    let broken = body(&[
        of("<a:t>X</a:t>"),
        "<a:br><a:rPr b=\"1\"/></a:br>".to_owned(),
        of("<a:t>Y</a:t>"),
    ]);
    assert_merged(&old, &[&target("X\nY")], &broken);

    // These codes have texts of their own.
    assert_eq!(texts, ["[1/]X[2/][3/]"]);
    let merged = merge_to("pl", &document(&old, "", ""), &["Z[1/]X[2/]Y[3/]V"]);
    assert_eq!(merged.issues, []);
    for run in merged.body().split("</a:r>") {
        assert!(run.matches("<a:t").count() <= 1, "{run}");
    }
}

#[test]
fn empty_text_does_not_go_to_the_next_code() {
    let body = |text: &str| {
        let text = format!("<w:t>{text}</w:t><w:br/><w:t>b</w:t>");
        paragraph(&[format!("<w:r>{text}</w:r>")])
    };
    let old = body("a").replacen("<w:t>", "<w:t></w:t><w:t>", 1);
    let texts = shown(&document(&old, "", ""));
    assert_merged(&old, &[&texts[0].replace('a', "x")], &body("x"));
}

#[test]
fn formatting_is_found_after_other_elements() {
    let old = "<w:r><w:proofErr/><w:rPr><w:b/></w:rPr><w:t>a</w:t></w:r>";
    let body = paragraph(&[link_field(old)]);
    let merged = merge_to("he", &document(&body, "", ""), &["[1/]ב[2/]"]);
    let merged = merged.body();
    let new = run("<w:b/><w:bCs/><w:rtl/>", "ב");
    assert!(merged.contains(&new), "{merged}");
}

/// Its picture is in a run that belongs to the paragraph before.
#[test]
fn names_are_translated_in_a_run_with_the_end_of_a_link() {
    let mark = |kind| format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#);
    let code = "<w:instrText>HYPERLINK</w:instrText>";
    let start = format!("<w:r>{}{code}{}</w:r>", mark("begin"), mark("separate"));
    let picture = r#"<w:drawing><wp:docPr xmlns:wp="wp" name="cat"/></w:drawing>"#;
    let last = format!("<w:r>{}{picture}</w:r>", mark("end"));
    let inside = paragraph(&[run("", "one"), start]) + &paragraph(&[last, run("", "two")]);
    let text_box = format!("<w:r><w:txbxContent>{inside}</w:txbxContent></w:r>");
    let old = paragraph(&[text_box, run("", "outer")]);
    let texts = shown(&document(&old, "", ""));
    assert_eq!(texts, ["outer", "one[1/]", "cat", "two"]);
    let new = old.replace("cat", "KOT").replace("two", "TWO");
    assert_merged(&old, &["outer", "one[1/]", "KOT", "TWO"], &new);
    let new = shown(
        merge_to(
            "pl",
            &document(&old, "", ""),
            &["outer", "ONE[1/]", "KOT", "TWO"],
        )
        .file
        .as_slice(),
    );
    assert_eq!(new, ["outer", "ONE[1/]", "KOT", "TWO"]);
}

/// The text of the drawing belongs to the paragraph around it.
#[test]
fn a_run_in_a_drawing_has_text_even_if_codes_start_and_end_it() {
    let drawing = |text: &str| {
        let inner = format!(r#"<a:p><a:r><a:rPr b="1"/>{text}</a:r></a:p>"#);
        format!("<w:r><w:drawing>{inner}</w:drawing></w:r>")
    };
    let old = paragraph(&[link_field(&(run("", "a") + &drawing("<a:t>q</a:t>")))]);
    let texts = shown(&document(&old, "", ""));
    assert_eq!(texts, ["[1/]a[2/]q[3/]"]);
    let new = old.replace("<a:t>q</a:t>", "<a:t/>").replace(">a<", ">b<");
    assert_merged(&old, &["[1/]b[2/][3/]"], &new);
}

/// The texts of its copy are extracted, as in a paragraph.
#[test]
fn a_copy_in_a_phonetic_guide_stays() {
    let mc = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
    let inside = paragraph(&[run("", "inside")]);
    let text_box = format!("<w:r><w:txbxContent>{inside}</w:txbxContent></w:r>");
    let copy = format!("<mc:Fallback>{}</mc:Fallback>", run("", "copy"));
    let both = format!(
        "<mc:AlternateContent {mc}><mc:Choice>{text_box}</mc:Choice>{copy}</mc:AlternateContent>"
    );
    for (name, other) in [("rt", "rubyBase"), ("rubyBase", "rt")] {
        let other = format!("<w:{other}>{}</w:{other}>", run("", "other"));
        let ruby = format!("<w:ruby><w:{name}>{both}</w:{name}>{other}</w:ruby>");
        let old = paragraph(&[format!("<w:r>{ruby}</w:r>")]);
        let texts = shown(&document(&old, "", ""));
        let targets: Vec<String> = texts
            .iter()
            .map(|t| t.replace("inside", "INSIDE"))
            .collect();
        assert_ne!(texts, targets);
        let targets: Vec<&str> = targets.iter().map(String::as_str).collect();
        assert_merged(&old, &targets, &old.replace("inside", "INSIDE"));
    }
}

/// The run around the text box ends in it, so the copy is text of the paragraph.
#[test]
fn a_copy_with_text_of_the_outer_paragraph_stays() {
    let mc = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
    let inside = paragraph(&[run("", "inside")]);
    let old = format!(
        "<w:p><w:r><mc:AlternateContent {mc}><mc:Choice><w:r><w:txbxContent>{inside}\
         </w:txbxContent></w:r></mc:Choice><mc:Fallback>{}</mc:Fallback>\
         </mc:AlternateContent></w:r></w:p>",
        run("", "outer")
    );
    let texts = shown(&document(&old, "", ""));
    let inside = texts.iter().position(|text| text == "inside").unwrap();
    let mut targets: Vec<&str> = texts.iter().map(String::as_str).collect();
    targets[inside] = "INSIDE";
    assert_merged(&old, &targets, &old.replace("inside", "INSIDE"));
}

#[test]
fn a_copy_whose_paragraph_was_joined_stays() {
    let mc = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
    let deleted = "<w:pPr><w:rPr><w:del/></w:rPr></w:pPr>";
    let old = format!(
        r#"<w:p>{deleted}<w:r><w:fldChar w:fldCharType="begin"/><w:instrText>HYPERLINK x</w:instrText><w:fldChar w:fldCharType="separate"/></w:r><w:r><mc:AlternateContent {mc}><mc:Choice><w:txbxContent><w:p/><w:p>{deleted}<w:r><w:fldChar w:fldCharType="end"/><w:txbxContent>{}</w:txbxContent></w:r></w:p></w:txbxContent></mc:Choice><mc:Fallback><w:txbxContent><w:p>{deleted}{}</w:p></w:txbxContent></mc:Fallback></mc:AlternateContent></w:r></w:p>{}"#,
        paragraph(&[run("", "inside")]),
        run("", "copy"),
        paragraph(&[run("", "after")]),
    );
    let texts = shown(&document(&old, "", ""));
    let targets: Vec<String> = texts
        .iter()
        .map(|text| text.replace("inside", "INSIDE"))
        .collect();
    assert_ne!(texts, targets);
    let targets: Vec<&str> = targets.iter().map(String::as_str).collect();
    assert_merged(&old, &targets, &old.replace("inside", "INSIDE"));
}

/// A body in a short form: `{H` and `{P` begin a link and a page number, `}` ends either, and
/// a text box is a `<box>`.
fn short(body: &str) -> String {
    let mark = |kind| format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#);
    let field = |code| {
        let code = format!("<w:instrText>{code}</w:instrText>");
        format!("{}{code}{}", mark("begin"), mark("separate"))
    };
    let mc = r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
    body.replace("{H", &field("HYPERLINK x"))
        .replace("{P", &field("PAGE"))
        .replace('}', &mark("end"))
        .replace("box>", "w:txbxContent>")
        .replace("<both>", &format!("<mc:AlternateContent {mc}>"))
        .replace("</both>", "</mc:AlternateContent>")
}

/// Where links in the text box end like this, the text of its copy is extracted, with the
/// paragraph or as one of its own.
#[test]
fn a_copy_in_a_link_over_two_paragraphs_stays() {
    let around = |links: &str| {
        let copy = "<mc:Fallback><box><w:p><w:r><w:t>b</w:t></w:r></w:p></box></mc:Fallback>";
        short(&format!(
            "<both><mc:Choice><box>{links}</box></mc:Choice>{copy}</both>"
        ))
    };
    let first = "<w:p><w:r>{H}{H</w:r></w:p><w:p><w:r>}</w:r><w:r><w:t>a</w:t></w:r></w:p>";
    let begin = short("<w:p><w:r>{H</w:r></w:p>");
    let end = short("<w:r>}</w:r></w:p>");
    let old = format!("{begin}<w:p><w:r>{}</w:r>{end}", around(first));
    assert_eq!(shown(&document(&old, "", "")), ["a", "b"]);
    let new = old.replace(">a<", ">x<");
    assert_merged(&old, &["x", "b"], &new);
    assert_merged(&old, &["x", "y"], &new.replace(">b<", ">y<"));

    let inner = "<box><w:p><w:r><w:t>a</w:t></w:r></w:p></box>";
    let second = format!("<w:p><w:r>{{H}}{{H</w:r></w:p><w:p><w:r>}}{inner}</w:r></w:p>");
    let begin = short("<w:p><w:r>{H</w:r>");
    let old = format!("{begin}<w:r>{}</w:r></w:p><w:p>{end}", around(&second));
    assert_eq!(shown(&document(&old, "", "")), ["", "a", "b"]);
    let new = old.replace(">a<", ">x<");
    assert_merged(&old, &["", "x", "b"], &new);
    assert_merged(&old, &["", "x", "y"], &new.replace(">b<", ">y<"));
}

/// Okapi reads the ends of these paragraphs where they are not.
#[test]
fn paragraphs_mixed_by_links_stay_as_they_are() {
    let links = "<w:p><w:r>{H</w:r></w:p><w:p><w:r>{H</w:r><w:r>}}</w:r></w:p>";
    let links = format!("<w:p><w:r>{{H</w:r><w:r><box>{links}</box></w:r></w:p>");
    let first = format!("<w:p><w:r><box>{links}<w:p><w:r>}}</w:r></w:p></box></w:r></w:p>");
    let inner = "<box><w:p><w:r>{H</w:r><w:r>}<w:t>a</w:t></w:r></w:p></box>";
    let second = format!("<w:p><w:r>{{H</w:r></w:p><w:p><w:r>}}{inner}</w:r></w:p>");
    let one = short(&(first + &second));

    let links = "<w:p><w:r>{H</w:r></w:p><w:p><w:r><w:t>a</w:t>}{H</w:r></w:p>";
    let links = format!("<box>{links}<w:p><w:r>}}</w:r></w:p></box>");
    let other = short(&format!("<w:p><w:r>{{H</w:r><w:r>{links}}}</w:r></w:p>"));

    for old in [one, other] {
        let file = document(&old, "", "");
        let texts = shown(&file);
        let targets: Vec<String> = texts.iter().map(|text| text.replace('a', "x")).collect();
        assert_ne!(texts, targets);
        let targets: Vec<&str> = targets.iter().map(String::as_str).collect();
        let merged = merge_to("pl", &file, &targets);
        assert_eq!(merged.body(), old);
        assert_eq!(merged.issues, [IssueKind::NotWritten]);
    }
}

/// Only the paragraph with two ends of links is not written.
#[test]
fn paragraphs_next_to_mixed_ones_are_written() {
    let mixed = "<w:p><w:r><w:t>a</w:t>{H</w:r></w:p><w:p><w:r>}{H</w:r></w:p>";
    let mixed = format!("{mixed}<w:p><w:r>}}</w:r></w:p>");
    let rest = paragraph(&[run("", "b")]);
    let text_box = format!("<w:r><box>{mixed}{rest}</box></w:r>");
    let old = short(&paragraph(&[text_box, run("", "c")]));
    let file = document(&old, "", "");
    let texts = shown(&file);
    assert_eq!(texts.len(), 3, "{texts:?}");
    let first = texts[1].replace('a', "x");
    let merged = merge_to("pl", &file, &["z", &first, "y"]);
    let new = old.replace(">b<", ">y<").replace(">c<", ">z<");
    assert_eq!(merged.body(), new);
    assert_eq!(merged.issues, [IssueKind::NotWritten]);
    assert_merged(&old, &["z", &texts[1], "y"], &new);
}

#[test]
fn a_text_box_in_a_mixed_paragraph_loses_its_copy() {
    let text_box = |text: &str| format!("<box>{}</box>", paragraph(&[run("", text)]));
    let copy = format!("<mc:Fallback>{}</mc:Fallback>", text_box("b"));
    let both = |copy: &str| {
        let choice = format!("<mc:Choice>{}</mc:Choice>", text_box("b"));
        let both = format!("<w:r><both>{choice}{copy}</both></w:r>");
        let mixed = format!("<w:p>{both}<w:r><w:t>a</w:t>{{H</w:r></w:p>");
        short(&(mixed + "<w:p><w:r>}{H</w:r></w:p><w:p><w:r>}</w:r></w:p>"))
    };
    let file = document(&both(&copy), "", "");
    let texts = shown(&file);
    assert_eq!(texts[1..], ["b"]);
    let merged = merge_to("pl", &file, &[&texts[0].replace('a', "x"), "y"]);
    assert_eq!(merged.body(), both("").replace(">b<", ">y<"));
    assert_eq!(merged.issues, [IssueKind::NotWritten]);
}

/// There can be much before the formatting that a run does not have.
#[test]
fn line_feeds_in_a_large_run_are_quick() {
    let size = 50_000;
    let inner = "<a:x/>".repeat(size);
    let drawing = format!("<w:drawing><a:p><a:r><a:t>q</a:t>{inner}</a:r></a:p></w:drawing>");
    let old = paragraph(&[link_field(&format!("<w:r>{drawing}</w:r>"))]);
    let file = document(&old, "", "");
    let texts = shown(&file);
    let target = texts[0].replacen('q', &("q".to_owned() + &"\n".repeat(size)), 1);
    assert_ne!(texts[0], target);
    let start = std::time::Instant::now();
    let merged = merge_to("pl", &file, &[&target]);
    assert!(start.elapsed().as_secs() < 10);
    assert_eq!(merged.body().matches("<a:br>").count(), size);
}

/// No run of the original says how to write the text, so there is a new one.
#[test]
fn new_runs_in_a_drawing_have_one_text() {
    let of = |format: &str, text: &str| format!("<a:r><a:rPr {format}/>{text}</a:r>");
    let body = |before: &str, after: &str| {
        let link = format!("<w:hyperlink>{after}</w:hyperlink>");
        let drawing = format!("<w:drawing><a:p>{before}{link}</a:p></w:drawing>");
        paragraph(&[format!("<w:r>{drawing}</w:r>")])
    };
    let after = of("b=\"1\"", "<a:t>bold</a:t>") + &of("i=\"1\"", "<a:t>ital</a:t>");
    let old = body("", &after);
    let texts = shown(&document(&old, "", ""));
    for (text, new) in [
        (
            "a\tb",
            "<a:r><a:t>a</a:t></a:r><a:r><a:t>\t</a:t></a:r><a:r><a:t>b</a:t></a:r>",
        ),
        (
            "a\nb",
            "<a:r><a:t>a</a:t></a:r><a:br></a:br><a:r><a:t>b</a:t></a:r>",
        ),
    ] {
        let target = text.to_owned() + &texts[1];
        assert_merged(&old, &["", &target], &body(new, &after));
    }
    let hidden = run("<w:vanish/>", "secret");
    let bold = of("b=\"1\"", "<a:t>a</a:t><a:ext/><a:t>b</a:t>");
    let old = format!("<a:p>{hidden}{bold}</a:p>");
    let texts = shown(&document(&old, "", ""));
    assert_eq!(texts, ["[1/][2]a[3/]b[/2]"]);
    let bold = of("b=\"1\"", "<a:t>ab</a:t>");
    let new = format!("<a:p>{hidden}{bold}<a:r><a:ext/><a:t/></a:r></a:p>");
    assert_merged(&old, &["[1/][2]ab[/2][3/]"], &new);
}

/// Another field begins in the run where a link from the paragraph before ends.
#[test]
fn fields_over_three_paragraphs_stay_as_they_are() {
    let mark = |kind| format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#);
    let start = |code: &str| {
        let code = format!("<w:instrText>{code}</w:instrText>");
        format!("{}{code}{}", mark("begin"), mark("separate"))
    };
    let end = mark("end");
    let style = r#"<w:pPr><w:pStyle w:val="Heading1"/></w:pPr>"#.to_owned();
    for (code, before) in [("HYPERLINK", run("", "three")), ("PAGE", String::new())] {
        let body = [
            paragraph(&[run("", "one"), format!("<w:r>{}</w:r>", start("HYPERLINK"))]),
            paragraph(&[
                style.clone(),
                format!("<w:r>{end}{}</w:r>", start(code)),
                run("", "two"),
            ]),
            paragraph(&[before, format!("<w:r>{end}</w:r>"), run("", "four")]),
        ]
        .concat();
        let file = document(&body, "", "");
        let texts = shown(&file);
        let target = texts[0].replace("one", "ONE");
        let merged = merge_to("pl", &file, &[&target]);
        assert_eq!(merged.body(), body);
        assert_eq!(merged.issues, [IssueKind::NotWritten]);
    }
}
