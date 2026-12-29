//! HTML to XLIFF and back, checked against files written by Tikal.

use okapi_core::{Encoding, MergeReport, encode, merge};
use okapi_html::{Config, HtmlFilter};
use okapi_xliff::{Options, extract, read};

const STRUCTURE: &str = include_str!("../../../oracle/configs/okf_html@structure.fprm");
const PAGE: &str = include_str!("golden/page.html");
const STRUCTURED: &str = include_str!("golden/structure.html");

fn options<'o>(original: &'o str, encoding: &'o str, config_id: Option<&'o str>) -> Options<'o> {
    Options {
        original,
        source_language: "en",
        target_language: Some("pl"),
        mime_type: "html",
        encoding,
        config_id,
    }
}

/// Extracts `input`, replaces some texts in the targets and merges it back.
fn translate(config: Config, input: &str, texts: &[(&str, &str)]) -> (String, MergeReport) {
    let filter = HtmlFilter::new(config);
    let mut xliff = extract(&filter, input, options("x.html", "UTF-8", None)).unwrap();
    for (from, to) in texts {
        let target = |text: &str| format!("<target xml:lang=\"pl\">{text}</target>");
        assert!(xliff.contains(&target(from)), "{from} is not in {xliff}");
        xliff = xliff.replace(&target(from), &target(to));
    }
    merge(&filter, input, &read(&xliff).unwrap()).unwrap()
}

fn translated(input: &str, texts: &[(&str, &str)]) -> String {
    let (output, report) = translate(Config::html(), input, texts);
    assert_eq!(report.issues, []);
    output
}

#[test]
fn the_xliff_is_the_one_tikal_writes() {
    let options = |name, encoding, config| Options {
        mime_type: "text/html",
        ..options(name, encoding, config)
    };
    let xliff = extract(
        &HtmlFilter::default(),
        PAGE,
        options("page.html", "utf-8", None),
    );
    assert_eq!(xliff.unwrap(), include_str!("golden/page.html.xlf"));

    let xliff = extract(
        &HtmlFilter::new(Config::from_yaml(STRUCTURE).unwrap()),
        STRUCTURED,
        options("structure.html", "UTF-8", Some("okf_html@structure.fprm")),
    );
    assert_eq!(xliff.unwrap(), include_str!("golden/structure.html.xlf"));
}

#[test]
fn a_merge_without_changes_only_sets_the_language() {
    let (output, report) = translate(Config::html(), PAGE, &[]);
    assert_eq!(output, PAGE.replace("lang=\"en\"", "lang=\"pl\""));
    assert_eq!(report.issues, []);

    let config = Config::from_yaml(STRUCTURE).unwrap();
    let (output, _) = translate(config, STRUCTURED, &[]);
    assert_eq!(output, STRUCTURED.replace("lang=\"en\"", "lang=\"pl\""));
}

#[test]
fn only_translated_text_changes() {
    let input = "<P  class=a >  One\n  day </P><p>it's &copy; \"2026\"</p>";
    assert_eq!(
        translated(input, &[("One day", "Pewnego dnia")]),
        "<P  class=a >  Pewnego dnia </P><p>it's &copy; \"2026\"</p>"
    );
}

#[test]
fn text_and_attributes_are_encoded() {
    assert_eq!(
        translated(
            "<p title='tip'>one</p>",
            &[("tip", "it's \"R&amp;D\""), ("one", "a &lt; b")]
        ),
        "<p title='it&#39;s &quot;R&amp;D&quot;'>a &lt; b</p>"
    );
}

#[test]
fn an_unquoted_attribute_gets_quotes_when_it_changes() {
    let input = "<img alt=map src=a.png><img alt=plan>";
    assert_eq!(
        translated(input, &[("map", "duża mapa")]),
        "<img alt=\"duża mapa\" src=a.png><img alt=plan>"
    );
}

#[test]
fn codes_can_move_and_attributes_in_them_are_translated() {
    let input = "<p>See <a href=\"x\" title=\"tip\">all</a> <b>trains</b></p>";
    let from = "See <bpt id=\"1\">[#$dp1]</bpt>all<ept id=\"1\">&lt;/a></ept> \
                <bpt id=\"2\">&lt;b></bpt>trains<ept id=\"2\">&lt;/b></ept>";
    let to = "<g id=\"2\">Pociągi</g>: <g id=\"1\">wszystkie</g>";
    assert_eq!(
        translated(input, &[("tip", "rada"), (from, to)]),
        "<p><b>Pociągi</b>: <a href=\"x\" title=\"rada\">wszystkie</a></p>"
    );
}

#[test]
fn badly_nested_tags_survive() {
    let input = "<p>1 <b>2 <i>3</b> 4</i> 5 </em> 6 <center>x</p>";
    let from = "1 <bpt id=\"1\">&lt;b></bpt>2 <bpt id=\"2\">&lt;i></bpt>3\
                <ept id=\"1\">&lt;/b></ept> 4<ept id=\"2\">&lt;/i></ept> 5 \
                <it id=\"3\" pos=\"close\">&lt;/em></it> 6";
    let to = from.replace("4", "cztery");
    assert_eq!(
        translated(input, &[(from, &to)]),
        input.replace("4", "cztery")
    );
}

#[test]
fn whitespace_in_pre_is_text() {
    let input = "<pre>\r\n a\r\n b</pre>";
    assert_eq!(
        translated(input, &[("\n a\n b", "\n  c\n d")]),
        "<pre>\r\n  c\r\n d</pre>"
    );
}

#[test]
fn a_group_without_an_end_does_not_swallow_what_follows() {
    let input = "<p>before <table title=\"tip\"/> after</p><p>next</p>";
    let from = "before <ph id=\"1\">[#$sg1]</ph>";
    let to = "PRZED <ph id=\"1\">[#$sg1]</ph> KONIEC";
    let texts = [
        ("tip", "RADA"),
        ("after", "PO"),
        ("next", "DALEJ"),
        (from, to),
    ];
    let (output, report) = translate(Config::xhtml(), input, &texts);
    assert_eq!(report.issues, []);
    assert_eq!(
        output,
        "<p>PRZED <table title=\"RADA\"/> KONIEC PO</p><p>DALEJ</p>"
    );
}

#[test]
fn what_is_in_a_group_without_an_end_stays_in_order() {
    let input = "one<ul><li>two</li><b translate=\"no\"><i></b><p translate=\"no\"></i> ";
    let from = "one<ph id=\"1\">[#$sg1]</ph><ph id=\"2\">&lt;b translate=\"no\">&lt;i>&lt;/b></ph>";
    let to = from.replace("one", "raz");
    let (output, report) = translate(Config::xhtml(), input, &[(from, &to), ("two", "dwa")]);
    assert_eq!(report.issues, []);
    assert_eq!(output, input.replace("one", "raz").replace("two", "dwa"));
}

#[test]
fn attributes_are_encoded_where_references_are_kept() {
    let config = "preserve_character_entities: true\n\
         attributes:\n  title: {ruleTypes: [ATTRIBUTE_TRANS]}\n\
         elements:\n  p: {ruleTypes: [TEXTUNIT]}\n";
    let (output, _) = translate(
        Config::from_yaml(config).unwrap(),
        "<p title=\"a&amp;lt;b\">c&amp;lt;d</p>",
        &[
            ("a&amp;lt;b", "x&amp;lt;b"),
            ("c&amp;amp;lt;d", "y&amp;amp;lt;d"),
        ],
    );
    assert_eq!(output, "<p title=\"x&amp;lt;b\">y&amp;lt;d</p>");
}

#[test]
fn carriage_returns_are_not_doubled() {
    let input = "<pre>hi\r\n</pre>";
    assert_eq!(
        translated(input, &[("hi\n", "a&#13;\nb")]),
        "<pre>a\r\nb</pre>"
    );
}

#[test]
fn characters_missing_from_the_encoding_become_references() {
    let filter = HtmlFilter::default();
    let text = "<p>é ł</p><![CDATA[ąé]]><p>ą</p>".to_owned();
    let latin = Encoding::for_label("iso-8859-1").unwrap();
    assert_eq!(
        encode(&filter, text, latin),
        b"<p>\xE9 &#322;</p><![CDATA[]]>&#261;<![CDATA[\xE9]]><p>&#261;</p>"
    );
}

#[test]
fn references_interrupt_only_real_cdata_sections() {
    let filter = HtmlFilter::default();
    let latin = Encoding::for_label("iso-8859-1").unwrap();
    for text in [
        "<!-- <![CDATA[ --><p>ą</p>",
        "<p title=\"<![CDATA[\">ą</p>",
        "<script>'<![CDATA['</script><p>ą</p>",
    ] {
        assert_eq!(
            encode(&filter, text.to_owned(), latin),
            text.replace('ą', "&#261;").as_bytes()
        );
    }
}

#[test]
fn cdata_in_a_protected_element_stays_in_place() {
    let config = "inlineCdata: true\nelements:\n  p: {ruleTypes: [TEXTUNIT]}\n\
         \x20 b: {ruleTypes: [INLINE]}\n  '.*':\n    ruleTypes: [EXCLUDE]\n\
         \x20   conditions: [translate, EQUALS, 'no']\n";
    let input = "<p>hi <b translate=\"no\">x<![CDATA[one]]>y<![CDATA[two]]>z</b> bye</p>";
    let from = "hi <bpt id=\"1\">&lt;![CDATA[</bpt>one<ept id=\"1\">]]&gt;</ept>\
         <bpt id=\"2\">&lt;![CDATA[</bpt>two<ept id=\"2\">]]&gt;</ept>\
         <ph id=\"3\">&lt;b translate=\"no\">xyz&lt;/b></ph> bye";
    let to = from.replace("hi", "HI").replace("one", "1 > 0");
    let (output, report) = translate(Config::from_yaml(config).unwrap(), input, &[(from, &to)]);
    assert_eq!(report.issues, []);
    assert_eq!(output, input.replace("hi", "HI").replace("one", "1 > 0"));
}

#[test]
fn found_codes_keep_their_line_ends() {
    let config = "useCodeFinder: true\ncodeFinderRules: \"#v1\\ncount.i=1\\nrule0=\\\\n\"\n\
         preserve_whitespace: true\n\
         elements:\n  pre: {ruleTypes: [TEXTUNIT, PRESERVE_WHITESPACE]}\n";
    let from = "a<ph id=\"1\">\n</ph>b";
    let (output, report) = translate(
        Config::from_yaml(config).unwrap(),
        "<pre>a\r\nb</pre>",
        &[(from, &from.replace('a', "X"))],
    );
    assert_eq!(report.issues, []);
    assert_eq!(output, "<pre>X\r\nb</pre>");
}

#[test]
fn protected_elements_that_overlap_a_group_are_not_repeated() {
    let input = "one<optgroup><i translate=\"no\"><?xml?></i></ul>";
    let from = "one<ph id=\"1\">[#$sg1]</ph><ph id=\"2\">&lt;i translate=\"no\">&lt;/i></ph>";
    let to = from.replace("one", "raz");
    let (output, report) = translate(Config::xhtml(), input, &[(from, &to)]);
    assert_eq!(report.issues, []);
    assert_eq!(output, input.replace("one", "raz"));
}

#[test]
fn deeply_nested_units_merge_in_linear_time() {
    const N: usize = 50_000;
    let input = "<p>a".repeat(N);
    // Copying each unit into the one around it would take gigabytes.
    let xliff = extract(
        &HtmlFilter::new(Config::xhtml()),
        &input,
        options("x.html", "UTF-8", None),
    );
    let xliff = xliff.unwrap().replace("\"pl\">a<", "\"pl\">b<");
    let filter = HtmlFilter::new(Config::xhtml());
    let (output, _) = merge(&filter, &input, &read(&xliff).unwrap()).unwrap();
    assert!(output == input.replace('a', "b"));
}

#[test]
fn a_translation_for_an_empty_unit_is_written_once() {
    let input = "x<td><i translate=\"no\"><script>";
    let xliff = extract(
        &HtmlFilter::new(Config::xhtml()),
        input,
        options("x.html", "UTF-8", None),
    );
    let xliff = xliff.unwrap();
    assert!(xliff.contains("<target xml:lang=\"pl\"></target>"));
    let filter = HtmlFilter::new(Config::xhtml());
    let xliff = xliff.replace("</target>", "@</target>");
    let (output, _) = merge(&filter, input, &read(&xliff).unwrap()).unwrap();
    assert_eq!(
        output.matches('@').count(),
        xliff.matches("@</target>").count()
    );
    assert_eq!(output.len(), input.len() + output.matches('@').count());
}

#[test]
fn repeated_codes_cannot_fill_the_memory() {
    let filter = HtmlFilter::new(Config::xhtml());
    let nested = |depth| "<p>a<ul><li>b".repeat(depth) + &"</li></ul></p>".repeat(depth);
    let merged = |depth| {
        let input = nested(depth);
        let xliff = extract(&filter, &input, options("x.html", "UTF-8", None)).unwrap();
        let repeated = xliff.replace("[#$sg", "\u{1}[#$sg");
        let repeated: String = repeated
            .lines()
            .map(
                |line| match line.find("<ph id=").filter(|_| line.starts_with("<target")) {
                    Some(at) => {
                        let end = line.find("</ph>").unwrap() + "</ph>".len();
                        format!("{}{}{}\n", &line[..end], &line[at..end], &line[end..])
                    }
                    None => format!("{line}\n"),
                },
            )
            .collect();
        let translations = read(&repeated.replace('\u{1}', "")).unwrap();
        merge(&filter, &input, &translations).map(|(output, _)| output.len())
    };
    assert!(merged(3).unwrap() > nested(3).len() * 2);
    assert_eq!(merged(60), Err(okapi_core::FilterError::TooLarge));
}
