//! XML and DITA to XLIFF and back, checked against files written by Tikal.

use std::sync::Arc;

use okapi_core::{Encoding, Event, Filter, FilterError, IssueKind, MergeReport, decode, merge};
use okapi_html::{Config, HtmlFilter, Subfilter, XmlConfig, XmlStreamFilter};
use okapi_xliff::{Options, extract, read};

const TOPIC: &str = include_str!("golden/topic.dita");
const CATALOG: &str = include_str!("golden/catalog.xml");
const TEXTS: &str = include_str!("../../../oracle/configs/okf_xmlstream@texts.fprm");
const SECTIONS: &str = include_str!("../../../oracle/configs/okf_xmlstream@sections.fprm");

fn dita() -> XmlStreamFilter {
    XmlStreamFilter::new(XmlConfig::dita()).unwrap()
}

/// A filter whose subfilters are for HTML.
fn configured(yaml: &str) -> XmlStreamFilter {
    let find = |name: &str| -> Result<Subfilter, FilterError> {
        let config = match name {
            "okf_html" => Config::html(),
            "okf_html-wellFormed" => Config::xhtml(),
            _ => return Err(FilterError::Unsupported(name.to_owned())),
        };
        Ok(Arc::new(HtmlFilter::new(config)))
    };
    XmlStreamFilter::with_subfilters(XmlConfig::from_yaml(yaml).unwrap(), find).unwrap()
}

/// A filter for units in `<p>`, inline `<b>`, groups in `<list>` and the given options.
fn simple(options: &str) -> XmlStreamFilter {
    configured(&format!(
        "{options}
attributes:
  title: {{ruleTypes: [ATTRIBUTE_TRANS]}}
  id: {{ruleTypes: [ATTRIBUTE_ID]}}
elements:
  p: {{ruleTypes: [TEXTUNIT]}}
  b: {{ruleTypes: [INLINE]}}
  list: {{ruleTypes: [GROUP]}}
"
    ))
}

fn to_xliff(filter: &impl Filter, input: &str, name: &str, config: Option<&str>) -> String {
    let encoding = filter.declared_encoding(input.as_bytes());
    let options = Options {
        original: name,
        source_language: "en",
        target_language: Some("pl"),
        mime_type: "text/xml",
        encoding: encoding.as_deref().unwrap_or("UTF-8"),
        config_id: config,
    };
    extract(filter, input, options).unwrap()
}

/// Extracts `input`, replaces some texts in the targets and merges it back.
fn translate(
    filter: &XmlStreamFilter,
    input: &str,
    texts: &[(&str, &str)],
) -> (String, MergeReport) {
    let mut xliff = to_xliff(filter, input, "x.xml", None);
    for (from, to) in texts {
        let target = |text: &str| format!("<target xml:lang=\"pl\">{text}</target>");
        assert!(xliff.contains(&target(from)), "{from} is not in {xliff}");
        xliff = xliff.replace(&target(from), &target(to));
    }
    merge(filter, input, &read(&xliff).unwrap()).unwrap()
}

#[track_caller]
fn check(filter: &XmlStreamFilter, input: &str, texts: &[(&str, &str)], expected: &str) {
    let (output, report) = translate(filter, input, texts);
    assert_eq!(output, expected);
    assert_eq!(report.issues, []);
}

#[test]
fn the_xliff_is_the_one_tikal_writes() {
    assert_eq!(
        to_xliff(&dita(), TOPIC, "topic.dita", None),
        include_str!("golden/topic.dita.xlf")
    );
    let texts = Some("okf_xmlstream@texts.fprm");
    assert_eq!(
        to_xliff(&configured(TEXTS), CATALOG, "catalog.xml", texts),
        include_str!("golden/catalog.texts.xlf")
    );
    let sections = Some("okf_xmlstream@sections.fprm");
    assert_eq!(
        to_xliff(&configured(SECTIONS), CATALOG, "catalog.xml", sections),
        include_str!("golden/catalog.sections.xlf")
    );
}

#[test]
fn a_merge_without_changes_only_sets_the_language() {
    let default = XmlStreamFilter::new(XmlConfig::default()).unwrap();
    let both = simple("global_cdata_subfilter: okf_html\nglobal_pcdata_subfilter: okf_html");
    for filter in [dita(), configured(TEXTS), configured(SECTIONS)] {
        for input in [TOPIC, CATALOG] {
            let expected = input.replace("xml:lang=\"en\"", "xml:lang=\"pl\"");
            check(&filter, input, &[], &expected);
        }
    }
    let expected = CATALOG.replace("xml:lang=\"en\"", "xml:lang=\"pl\"");
    check(&default, CATALOG, &[], &expected);
    check(&both, CATALOG, &[], CATALOG);
}

#[test]
fn only_translated_text_changes() {
    let texts = [
        ("Take the filter out.", "Wyjmij \"filtr\" < & >."),
        ("Hot surface", "Gorąca \"powierzchnia\""),
    ];
    let escaped = texts.map(|(from, to)| (from, to.replace('&', "&amp;").replace('<', "&lt;")));
    let escaped = escaped.each_ref().map(|(from, to)| (*from, &**to));
    let expected = TOPIC
        .replace("xml:lang=\"en\"", "xml:lang=\"pl\"")
        .replace(texts[0].0, "Wyjmij &quot;filtr&quot; &lt; &amp; >.")
        .replace(texts[1].0, "Gorąca &quot;powierzchnia&quot;");
    check(&dita(), TOPIC, &escaped, &expected);
}

#[test]
fn a_byte_order_mark_does_not_hide_the_encoding() {
    let input = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?><p>x</p>";
    let declared = simple("").declared_encoding(input.as_bytes());
    assert_eq!(declared.as_deref(), Some("utf-8"));
    let latin = b"<?xml version='1.0' encoding='iso-8859-1'?><p>\xe9</p>";
    let declared = simple("").declared_encoding(latin).unwrap();
    let encoding = Encoding::for_label(&declared).unwrap();
    assert!(encoding.name().eq_ignore_ascii_case("windows-1252"));
    assert!(decode(latin).is_err());
}

#[test]
fn entities_of_the_document_stay_references() {
    let input = "<!DOCTYPE p [<!ENTITY co \"ACME\">]><p>By &co; &amp; me</p>";
    let texts = [("By &amp;co; &amp; me", "Od &amp;co; &amp; mnie &amp;x;")];
    let expected = "<!DOCTYPE p [<!ENTITY co \"ACME\">]><p>Od &co; &amp; mnie &amp;x;</p>";
    check(&simple(""), input, &texts, expected);
}

#[test]
fn options_say_what_is_escaped() {
    let text = [("x", "a>b\u{a0}'\"")];
    let quotes = |mode: u8| format!("quoteModeDefined: true\nquoteMode: {mode}");
    for (options, expected) in [
        (String::new(), "<p>a>b\u{a0}&apos;&quot;</p>"),
        (quotes(0), "<p>a>b\u{a0}'\"</p>"),
        (quotes(2), "<p>a>b\u{a0}&#39;&quot;</p>"),
        (quotes(3), "<p>a>b\u{a0}'&quot;</p>"),
        (
            "escapeGT: true\nescapeNbsp: true".to_owned(),
            "<p>a&gt;b&#x00a0;&apos;&quot;</p>",
        ),
    ] {
        check(&simple(&options), "<p>x</p>", &text, expected);
    }
}

#[test]
fn a_subfilter_reads_cdata_sections() {
    let filter = simple("global_cdata_subfilter: okf_html");
    let input = "<p><![CDATA[<i title=\"t\">one</i> &amp; two]]></p>";
    let inner = "<bpt id=\"1\">&lt;i [#$tu1_sf1_tu2]&gt;</bpt>one<ept id=\"1\">&lt;/i></ept>";
    let source = format!("{inner} &amp; two");
    let texts = [("t", "T"), (&*source, "dwa ]]> &lt;x>")];
    let (output, report) = translate(&filter, input, &texts);
    assert_eq!(output, "<p><![CDATA[dwa ]]&gt; &lt;x>]]></p>");
    assert_eq!(report.issues.len(), 1, "the codes are missing");
}

#[test]
fn a_subfilter_reads_texts_and_attributes() {
    let filter = simple("global_pcdata_subfilter: okf_html");
    let input = "<p title='a &lt;i&gt;b&lt;/i&gt;'>&lt;h1&gt;x&lt;/h1&gt; <b>y</b> &lt;b&gt;z&lt;/b&gt;</p>";
    let code = |id: u8, text: &str| {
        format!("<bpt id=\"{id}\">&lt;b></bpt>{text}<ept id=\"{id}\">&lt;/b></ept>")
    };
    let source = format!("{} {}", code(1, "y"), code(2, "z"));
    let target = format!("{} 'i' {}", code(1, "Y &amp; Y"), code(2, "Z"));
    let expected = "<p title='a &lt;i&gt;b&lt;/i&gt;'>&lt;h1&gt;X&lt;/h1&gt; \
                    <b>Y &amp;amp; Y</b> &amp;#39;i&amp;#39; &lt;b&gt;Z&lt;/b&gt;</p>";
    check(&filter, input, &[("x", "X"), (&source, &target)], expected);

    let source = "a <bpt id=\"1\">&lt;i></bpt>b<ept id=\"1\">&lt;/i></ept>";
    let target = source.replace("a <", "A' &amp; <");
    let expected = input.replace("'a &lt;", "'A&amp;#39; &amp;amp; &lt;");
    check(&filter, input, &[(source, &target)], &expected);
}

/// Groups, attributes and other units have a mark in the text that the subfilter reads,
/// or none, but stay in the document.
#[test]
fn what_is_inside_a_text_stays_there() {
    let filter = simple("global_pcdata_subfilter: okf_html");
    let input = "<p>one<list><p>two</p></list>three <b title=\"four\" id=\"i\">five</b>\
                 <![CDATA[six]]></p>";
    let unit = "one[#$sg1]three \
                <bpt id=\"1\">&lt;b [#$tu3] id=\"i\"></bpt>five<ept id=\"1\">&lt;/b></ept>";
    let changed = unit.replace("one", "3").replace("five", "5");
    let texts = [("two", "2"), ("four", "4"), ("six", "6"), (unit, &*changed)];
    let expected = "<p>3<list><p>2</p></list>three <b title=\"4\" id=\"i\">5</b>\
                    <![CDATA[6]]></p>";
    check(&filter, input, &texts, expected);

    // A translator who removes the mark of a group does not remove the group.
    let changed = changed.replace("[#$sg1]", " ");
    let expected = "<p>3 three <list><p>two</p></list><b title=\"four\" id=\"i\">5</b>\
                    <![CDATA[six]]></p>";
    check(&filter, input, &[(unit, &changed)], expected);
}

/// What a tag of the document and one written with references look like is the same for
/// the subfilter. Their order tells which is which.
#[test]
fn tags_and_escaped_tags_stay_what_they_are() {
    let filter = simple("global_pcdata_subfilter: okf_html");
    let input = "<p>&lt;b&gt;in&lt;/b&gt; <b>out</b></p>";
    let xliff = to_xliff(&filter, input, "x.xml", None);
    let source = "<target xml:lang=\"pl\"><bpt id=\"1\">";
    assert!(xliff.contains(source), "{xliff}");
    let xliff = xliff
        .replace("in<ept", "w<ept")
        .replace("out<ept", "poza<ept");
    let (output, _) = merge(&filter, input, &read(&xliff).unwrap()).unwrap();
    assert_eq!(output, "<p>&lt;b&gt;w&lt;/b&gt; <b>poza</b></p>");
}

/// A section in a text that a subfilter reads has no references, but must not end early.
#[test]
fn sections_in_a_text_have_no_escapes() {
    for filter in ["okf_html", "okf_html-wellFormed"] {
        let filter = simple(&format!(
            "inlineCdata: true\nglobal_pcdata_subfilter: {filter}"
        ));
        let input = "<p>x<![CDATA[a < b & c]]></p>";
        let xliff = to_xliff(&filter, input, "x.xml", None);
        let xliff = xliff.replace("a &lt; b &amp; c", "A < B & C ]]> &lt;D>");
        let xliff = xliff.replace("A < B & C", "A &lt; B &amp; C");
        let (output, _) = merge(&filter, input, &read(&xliff).unwrap()).unwrap();
        let expected = "<p>x<![CDATA[A < B & C ]]]]><![CDATA[> <D>]]></p>";
        assert_eq!(output, expected);
    }
}

/// Whitespace before a document does not make it an attribute.
#[test]
fn documents_can_begin_after_whitespace() {
    let both = "global_cdata_subfilter: okf_html\nglobal_pcdata_subfilter: okf_html";
    let filter = simple(&format!("inlineCdata: true\n{both}"));
    let input = "<p a=\"1\"> <![CDATA[one]]><list><p>ééé</p></list>two</p>";
    let texts = [("one", "1"), ("ééé", "3"), ("two", "2")];
    let expected = "<p a=\"1\"> <![CDATA[1]]><list><p>3</p></list>2</p>";
    let (output, _) = translate(&filter, input, &texts[..2]);
    assert_eq!(output, expected.replace('2', "two"));
    let input = "<p a=\"1\"> <b/>one<list><p>x</p></list>two</p>";
    let texts = [(
        "<ph id=\"1\">&lt;b/></ph>one[#$sg1]two",
        "<ph id=\"1\">&lt;b/></ph>1 &amp;[#$sg1]2",
    )];
    let expected = "<p a=\"1\"> <b/>1 &amp;amp;<list><p>x</p></list>2</p>";
    check(&filter, input, &texts, expected);
}

/// A subfilter copies its codes, so it is known where each tag comes from.
#[test]
fn tags_can_move_and_change() {
    let filter = simple("global_pcdata_subfilter: okf_html");
    let pair = |id: u8, text: &str| {
        format!("<bpt id=\"{id}\">&lt;b></bpt>{text}<ept id=\"{id}\">&lt;/b></ept>")
    };
    let input = "<p>&lt;b&gt;in&lt;/b&gt; <b>out</b></p>";
    let source = format!("{} {}", pair(1, "in"), pair(2, "out"));
    for (target, expected) in [
        (
            format!("{} {}", pair(2, "out"), pair(1, "in")),
            "<p><b>out</b> &lt;b&gt;in&lt;/b&gt;</p>",
        ),
        (pair(2, "out"), "<p><b>out</b></p>"),
        (
            format!("&lt;b>1&lt;/b> {}", pair(1, "in")),
            "<p>&amp;lt;b&gt;1&amp;lt;/b&gt; &lt;b&gt;in&lt;/b&gt;</p>",
        ),
    ] {
        let (output, _) = translate(&filter, input, &[(&source, &target)]);
        assert_eq!(output, expected);
    }

    // The subfilter puts quotes around the value, and the text direction into the tag.
    let input = "<p>x <b title=tip>y</b> &lt;b title=tip&gt;z&lt;/b&gt;</p>";
    let xliff = to_xliff(&filter, input, "x.xml", None);
    let xliff = xliff.replace("tip</target>", "a b</target>");
    let xliff = xliff.replace(">x <", ">X <");
    let (output, _) = merge(&filter, input, &read(&xliff).unwrap()).unwrap();
    let expected = "<p>X <b title=\"a b\">y</b> &lt;b title=\"a b\"&gt;z&lt;/b&gt;</p>";
    assert_eq!(output, expected);

    // What is new next to a tag is still text.
    let input = "<p title='x'><b/></p>";
    let texts = [("<ph id=\"1\">&lt;b/></ph>", "a &amp; &lt;<ph id=\"1\"/>>")];
    let expected = "<p title='x'>a &amp;amp; &amp;lt;<b/>&gt;</p>";
    let (output, _) = translate(&filter, input, &texts);
    assert_eq!(output, expected);
}

/// The language of a tag that a subfilter reads as well.
#[test]
fn languages_change_in_the_outer_document() {
    let filter = simple("global_pcdata_subfilter: okf_html");
    let input = "<p>one <b xml:lang=\"en\">two</b></p>";
    let xliff = to_xliff(&filter, input, "x.xml", None).replace("one", "1");
    let (output, _) = merge(&filter, input, &read(&xliff).unwrap()).unwrap();
    assert_eq!(output, "<p>1 <b xml:lang=\"pl\">two</b></p>");
}

#[test]
fn text_that_looks_like_a_mark_is_text() {
    let filter = simple("global_pcdata_subfilter: okf_html");
    let input = "<p>Use <b title=\"foo\">bar</b> or [#$tu2]</p>";
    let source =
        "Use <bpt id=\"1\">&lt;b [#$tu2]&gt;</bpt>bar<ept id=\"1\">&lt;/b></ept> or [#$tu2]";
    let texts = [("foo", "FOO"), (source, "Lub [#$tu2]")];
    let (output, _) = translate(&filter, input, &texts);
    assert_eq!(output, "<p>Lub [#$tu2]</p>");

    let input = "<p>See [#$sg1] here <list><p>x</p></list> end [#$sg1]</p>";
    let texts = [(
        "See [#$sg1] here [#$sg1] end [#$sg1]",
        "Zob. [#$sg1] tu [#$sg1] koniec [#$sg1]",
    )];
    let expected = "<p>Zob. [#$sg1] tu <list><p>x</p></list> koniec [#$sg1]</p>";
    check(&filter, input, &texts, expected);
}

#[test]
fn references_stay_what_they_are_for_a_subfilter() {
    let doctype = "<!DOCTYPE p [<!ENTITY co \"ACME\">]>";
    let input = format!("{doctype}<p title=\"in &co; x\">By &co; &amp;amp; me <b>x</b></p>");
    let filter = simple("global_pcdata_subfilter: okf_html");
    let code = "<bpt id=\"1\">&lt;b></bpt>x<ept id=\"1\">&lt;/b></ept>";
    let source = format!("By &amp;co; &amp; me {code}");
    let target = format!("Od &amp;co; &amp; mnie {code}");
    let texts = [("in &amp;co; x", "w &amp;co; y"), (&*source, &*target)];
    let expected = input.replace("By", "Od").replace("me <", "mnie <");
    check(
        &filter,
        &input,
        &texts,
        &expected.replace("in &co; x", "w &co; y"),
    );

    let filter = simple("preserve_character_entities: true\nglobal_pcdata_subfilter: okf_html");
    let input = "<p>one &lt;i&gt; &amp; &#169; <b>x</b></p>";
    let source = format!("one &lt;i> &amp; © {code}");
    let target = format!("1 &lt;i> &amp; é {code}");
    let expected = "<p>1 &lt;i&gt; &amp; é <b>x</b></p>";
    check(&filter, input, &[(&source, &target)], expected);

    let input = format!("{doctype}<p>By &co; me</p>");
    let texts = [("By &amp;co; me", "Od &amp;co; mnie")];
    let expected = format!("{doctype}<p>Od &co; mnie</p>");
    check(&filter, &input, &texts, &expected);
    // An attribute that only the subfilter translates.
    let filter = configured(
        "global_pcdata_subfilter: okf_html
elements: {p: {ruleTypes: [TEXTUNIT]}, b: {ruleTypes: [INLINE]}}",
    );
    let input = format!("{doctype}<p>x <b title=\"in &co; y\">z</b></p>");
    let texts = [("in &amp;co; y", "w &amp;co; z")];
    let expected = input.replace("in &co; y", "w &co; z");
    check(&filter, &input, &texts, &expected);

    // Without a subfilter the references are text, but an ampersand does not become one.
    let filter = simple("preserve_character_entities: true");
    let texts = [(
        "a &amp;amp; b&amp;#13;",
        "Tom & Jerry &amp;amp; &amp;eacute; &amp;#0;&#13;".replace(" & ", " &amp; "),
    )];
    let texts = texts.each_ref().map(|(from, to)| (*from, &**to));
    let expected = "<p>Tom &amp; Jerry &amp; &amp;eacute; &amp;#0;&#13;</p>";
    check(&filter, "<p>a &amp; b&#13;</p>", &texts, expected);
}

/// What is in a comment or a CDATA section is no reference.
#[test]
fn only_references_of_the_text_stay_references() {
    for options in ["", "global_pcdata_subfilter: okf_html"] {
        let filter = simple(&format!("inlineCdata: true\n{options}"));
        for other in ["<!-- &x; -->", "<![CDATA[&x;]]>", "<?x &x;?>"] {
            for name in ["fake", "#0", "1a"] {
                let input =
                    format!("<p>hello {other} world</p>").replace("&x;", &format!("&{name};"));
                let xliff = to_xliff(&filter, &input, "x.xml", None);
                let xliff = xliff.replace("hello", &format!("&amp;{name};"));
                let (output, _) = merge(&filter, &input, &read(&xliff).unwrap()).unwrap();
                let inner = if options.is_empty() { 1 } else { 2 };
                let escaped = format!("<p>&{}{name}; ", "amp;".repeat(inner));
                assert!(output.starts_with(&escaped), "{output}");
                assert!(output.contains(&input[9..input.len() - 10]), "{output}");
            }
        }
    }
}

/// Text of an outer unit can go on inside a unit, after an element without a rule ended
/// that. What is between stays between the same codes.
#[test]
fn text_around_other_units_does_not_break_elements() {
    let filter = simple("");
    let close = |id: u8| format!("<it id=\"{id}\" pos=\"close\">&lt;/b></it>");
    let input = "<p>one <p>b<b><span>three</span></b></p></p>";
    let xliff = to_xliff(&filter, input, "x.xml", None);
    assert!(xliff.contains(&format!("one three{}", close(1))), "{xliff}");
    let source = format!("one three{}", close(1));
    let texts = [(&*source, &*source.replace("one", "1"))];
    let expected = "<p>1 three<p>b<b><span></span></b></p></p>";
    check(&filter, input, &texts, expected);

    // It cannot go, as the element begins in another unit.
    let (output, report) = translate(&filter, input, &[(&source, "1")]);
    assert_eq!(output, expected.replace("1 three", "1"));
    let issues: Vec<_> = report.issues.iter().map(|issue| &issue.kind).collect();
    let expected = [
        &IssueKind::MissingCode("1".to_owned()),
        &IssueKind::MisplacedCodes,
    ];
    assert_eq!(issues, expected);

    // With a subfilter, the text stays as it is then.
    let filter = configured(&format!("global_pcdata_subfilter: okf_html\n{INLINE}"));
    let input = "<p><i>one</i> <u/> <p>b<b><span>three</span></b> x</p></p>";
    let close = "<it id=\"3\" pos=\"close\">&lt;/b></it>";
    let one = pair(1, "i", "one");
    let source = format!("{one} {EMPTY} three{close} x");
    let (output, report) = translate(&filter, input, &[(&source, &source.replace("one", "1"))]);
    assert_eq!(
        output,
        "<p><i>1</i> <u/> three<p>b<b><span></span></b> x</p></p>"
    );
    assert!(report.issues.is_empty());
    for target in [
        format!("{EMPTY} {one} 3{close} x"),
        format!("{EMPTY}{EMPTY} {one} 3{close} x"),
        format!("{one} {EMPTY} 3 x"),
    ] {
        let (output, report) = translate(&filter, input, &[(&source, &target)]);
        assert_eq!(output, input);
        let last = report.issues.last().map(|issue| &issue.kind);
        assert_eq!(last, Some(&IssueKind::NotWritten), "{target}");
    }
}

const INLINE: &str = "elements: {'[pq]': {ruleTypes: [TEXTUNIT]}, '[biu]': {ruleTypes: [INLINE]}}";
const EMPTY: &str = "<ph id=\"2\">&lt;u/></ph>";

fn pair(id: u8, tag: &str, text: &str) -> String {
    format!("<bpt id=\"{id}\">&lt;{tag}></bpt>{text}<ept id=\"{id}\">&lt;/{tag}></ept>")
}

/// Codes can move and repeat around other units, which go after them.
#[test]
fn other_units_are_written_once() {
    for subfilter in ["", "global_pcdata_subfilter: okf_html\n"] {
        let filter = configured(&format!("{subfilter}{INLINE}"));
        let one = pair(1, "i", "one");
        let input = "<p><i>one</i> <u/> <q>a<span>w</span> <b>x</b></q></p>";
        let source = format!("{one} {EMPTY} w {}", pair(3, "b", "x"));
        for (target, expected) in [
            (
                format!("{EMPTY} {one}"),
                "<p><u/> <i>one</i><q>a<span></span></q></p>",
            ),
            (
                format!("{one}{EMPTY}{EMPTY} {}", pair(3, "b", "y")),
                "<p><i>one</i><u/><u/> <b>y</b><q>a<span></span></q></p>",
            ),
        ] {
            let (output, _) = translate(&filter, input, &[(&source, &target)]);
            assert_eq!(output, expected, "{subfilter}");
        }

        // Nothing is copied together with what is between the codes.
        let input = "<p>x <b/><![CDATA[once]]><u/> y</p>";
        let codes = "<ph id=\"1\">&lt;b/></ph><ph id=\"2\">&lt;u/></ph>";
        let twice = format!("x {codes}{codes} y");
        let (output, _) = translate(&filter, input, &[(&format!("x {codes} y"), &twice)]);
        assert_eq!(output, "<p>x <b/><u/><b/><u/> y<![CDATA[once]]></p>");

        let input = "<p>x <q>a<span>w <?pi y?></span><i>z</i></q></p>";
        let code = "<ph id=\"1\">&lt;?pi y?></ph>";
        let source = format!("x w {code}{}", pair(2, "i", "z"));
        let target = source.replace(code, &code.repeat(2));
        let (output, _) = translate(&filter, input, &[(&source, &target)]);
        let expected = "<p>x w <?pi y?><?pi y?><i>z</i><q>a<span></span></q></p>";
        assert_eq!(output, expected);
    }
}

/// Tags with one name can look like a pair although another unit has their partners.
#[test]
fn elements_are_told_apart_by_nesting() {
    let input = "<p><u/> <i>z</i> <b> x <q>a <b> <span> y </span> </b></q> </b></p>";
    let empty = EMPTY.replace('2', "1");
    for (subfilter, expected, kind) in [
        ("", None, IssueKind::MisplacedCodes),
        (
            "global_pcdata_subfilter: okf_html\n",
            Some(input),
            IssueKind::NotWritten,
        ),
    ] {
        let filter = configured(&format!("{subfilter}{INLINE}"));
        let xliff = to_xliff(&filter, input, "x.xml", None);
        assert!(xliff.contains("<bpt id=\"3\">"), "{xliff}");
        let source = xliff
            .split("<target xml:lang=\"pl\">")
            .find(|text| text.starts_with("<ph"));
        let found = source.unwrap().split("</target>").next().unwrap();
        let target = found.replacen(
            &format!("{empty} {}", pair(2, "i", "z")),
            &format!("{} {empty}", pair(2, "i", "z")),
            1,
        );
        assert_ne!(found, target);
        let (output, report) = translate(&filter, input, &[(found, &target)]);
        match expected {
            Some(expected) => assert_eq!(output, expected),
            None => {
                let nested = "<b><q>a <b> <span></span></b></q> </b></p>";
                assert!(output.ends_with(nested), "{output}");
            }
        }
        let issues: Vec<_> = report.issues.iter().map(|issue| &issue.kind).collect();
        assert_eq!(issues, [&kind]);
    }
}

/// Some codes look as if they could be anywhere, but have only one tag of an element.
#[test]
fn split_elements_stay_in_order() {
    let config = |more: &str| {
        let rules = "attributes: {alt: {ruleTypes: [ATTRIBUTE_TRANS]}}
elements: {p: {ruleTypes: [TEXTUNIT]}, '[bi]': {ruleTypes: [INLINE]}, '.*': {ruleTypes: [EXCLUDE], conditions: [translate, EQUALS, 'no']}}";
        configured(&format!("{more}{rules}"))
    };
    let finder = "useCodeFinder: true
codeFinderRules: \"#v1\\ncount.i=1\\nrule0=\\\\{.*?\\\\}\\nsample=\\nuseAllRulesWhenTesting.b=true\"\n";
    for (more, input, codes) in [
        (
            "inlineCdata: true\n",
            "<p>a <b translate='no'>k <![CDATA[t]]> z</b> b</p>",
            ["<bpt", "<ph"],
        ),
        (
            finder,
            "<p>a {<b>} t {</b>} b</p>",
            ["<ph id=\"1\"", "<ph id=\"2\""],
        ),
    ] {
        let filter = config(more);
        let (output, report) = change(&filter, input, |xliff| {
            let start = xliff.find("<target xml:lang=\"pl\">a").unwrap();
            let (before, target) = xliff.split_at(start);
            let [first, second] = codes.map(|code| target.find(code).unwrap());
            let end = target.rfind(" b</target>").unwrap();
            let (one, two) = (&target[first..second], &target[second..end]);
            format!("{before}{}{two}{one}{}", &target[..first], &target[end..])
        });
        let issues: Vec<_> = report.issues.iter().map(|issue| &issue.kind).collect();
        assert_eq!(issues, [&IssueKind::MisplacedCodes], "{output}");
        let tags = |text: &str| -> Vec<String> {
            let tags = text.split('<').skip(1);
            tags.map(|tag| tag.split('>').next().unwrap().to_owned())
                .collect()
        };
        assert_eq!(tags(&output), tags(&input.replace("[t]", "[]")), "{output}");
    }
}

#[test]
fn only_sections_have_the_text_of_sections() {
    let config = "elements: {p: {ruleTypes: [TEXTUNIT]}, cdata: {ruleTypes: [INLINE]}}";
    let filter = configured(config);
    let entity = "<!DOCTYPE p [<!ENTITY co \"ACME\">]>";
    let input = format!("{entity}<p><cdata>hello &co;</cdata> world</p>");
    let code =
        |text: &str| format!("<bpt id=\"1\">&lt;cdata></bpt>{text}<ept id=\"1\">&lt;/cdata></ept>");
    let entity_code = "&amp;co;";
    let source = code(&format!("hello {entity_code}")) + " world";
    let target = code("a &lt; b &amp; c ]]> d") + " &amp;co;";
    let expected = format!("{entity}<p><cdata>a &lt; b &amp; c ]]&gt; d</cdata> &co;</p>");
    check(&filter, &input, &[(&source, &target)], &expected);

    let inline = |_: &str| -> Result<Subfilter, FilterError> {
        let config = Config::from_yaml(
            "inlineCdata: true\nassumeWellformed: true\nelements: {b: {ruleTypes: [INLINE]}}",
        )
        .unwrap();
        Ok(Arc::new(HtmlFilter::new(config)))
    };
    let config = "inlineCdata: true\nglobal_pcdata_subfilter: x\nattributes: {title: {ruleTypes: [ATTRIBUTE_TRANS]}}
elements: {p: {ruleTypes: [TEXTUNIT]}, b: {ruleTypes: [INLINE]}, list: {ruleTypes: [GROUP]}}";
    let config = XmlConfig::from_yaml(config).unwrap();
    let filter = XmlStreamFilter::with_subfilters(config, inline).unwrap();
    // A name in a section is a text.
    let input = "<p>one <list><p><![CDATA[two]]></p></list> <![CDATA[see [#$sg1]]]></p>";
    let (output, _) = change(&filter, input, |xliff| xliff.replace("one", "1"));
    assert_eq!(output, input.replace("one", "1"));
    let input = "<p><b title=\"foo\">one</b> <![CDATA[see <b [#$tu2]>two</b>]]></p>";
    let (output, _) = change(&filter, input, |xliff| {
        let (before, target) = xliff.split_at(xliff.find("<target xml:lang=\"pl\"><").unwrap());
        let start = target.find("<bpt").unwrap();
        let end = target.find("</ept>").unwrap() + "</ept>".len();
        format!("{before}{}1{}", &target[..start], &target[end..])
    });
    assert_eq!(output, "<p>1 <![CDATA[see <b [#$tu2]>two</b>]]></p>");
    // Codes can go into a section, or out of it.
    let input = "<p><![CDATA[hello]]> <b>world</b></p>";
    let (output, _) = change(&filter, input, |xliff| {
        let start = xliff.find("<target xml:lang=\"pl\"><bpt").unwrap();
        let (before, target) = xliff.split_at(start);
        let bold = &target[target.rfind("<bpt").unwrap()..target.rfind("</ept>").unwrap() + 6];
        let target = target.replace(bold, "");
        let end = target.find("<ept").unwrap();
        format!(
            "{before}{} {bold} a &lt; b{}",
            &target[..end],
            &target[end..]
        )
    });
    assert_eq!(
        output,
        "<p><![CDATA[hello ]]><b><![CDATA[world]]></b><![CDATA[ a < b]]> </p>"
    );
}

/// A filter with a subfilter that reads sections as a part of the text.
fn with_inline_sections(yaml: &str) -> XmlStreamFilter {
    let inline = |_: &str| -> Result<Subfilter, FilterError> {
        let config =
            "inlineCdata: true\nassumeWellformed: true\nelements: {b: {ruleTypes: [INLINE]}}";
        Ok(Arc::new(HtmlFilter::new(
            Config::from_yaml(config).unwrap(),
        )))
    };
    let config = XmlConfig::from_yaml(&format!("global_pcdata_subfilter: x\n{yaml}")).unwrap();
    XmlStreamFilter::with_subfilters(config, inline).unwrap()
}

const RULES: &str = "attributes: {title: {ruleTypes: [ATTRIBUTE_TRANS]}}
elements: {p: {ruleTypes: [TEXTUNIT]}, '[biu]': {ruleTypes: [INLINE]}, list: {ruleTypes: [GROUP]}}";

/// Merges `input` with `target` instead of the first target that has `source`.
fn retarget(
    filter: &XmlStreamFilter,
    input: &str,
    source: &str,
    target: &str,
) -> (String, Vec<IssueKind>) {
    let (output, report) = change(filter, input, |xliff| {
        let targets = xliff.match_indices("<target xml:lang=\"pl\">");
        let mut targets = targets.map(|(at, tag)| {
            let start = at + tag.len();
            start..start + xliff[start..].find("</target>").unwrap()
        });
        let found = targets.find(|target| xliff[target.clone()].contains(source));
        let found = found.unwrap_or_else(|| panic!("{source} is not in {xliff}"));
        format!("{}{target}{}", &xliff[..found.start], &xliff[found.end..])
    });
    let issues = report.issues.into_iter().map(|issue| issue.kind);
    (output, issues.collect())
}

#[test]
fn sections_that_are_text_in_the_xml_stay_text() {
    let html = configured(&format!("global_pcdata_subfilter: okf_html\n{RULES}"));
    for (input, expected) in [
        (
            "<p>&lt;![CDATA[hello]]&gt;</p>",
            "<p>&lt;![CDATA[a ]]]]&gt;&lt;![CDATA[&gt; b]]&gt;</p>",
        ),
        (
            "<p title=\"&lt;![CDATA[hello]]&gt;\"/>",
            "<p title=\"&lt;![CDATA[a ]]]]&gt;&lt;![CDATA[&gt; b]]&gt;\"/>",
        ),
        (
            "<p><![CDATA[hello]]></p>",
            "<p><![CDATA[a ]]]]><![CDATA[> b]]></p>",
        ),
    ] {
        let (output, issues) = retarget(&html, input, "hello", "a ]]> b");
        assert_eq!((&*output, &*issues), (expected, &[][..]));
    }
    // A section of the XML before one that is text does not change what that is.
    let filter = with_inline_sections(&format!("inlineCdata: true\n{RULES}"));
    let input = "<p><![CDATA[one]]> &lt;![CDATA[two]]&gt;</p>";
    let (output, _) = change(&filter, input, |xliff| {
        xliff.replace("two", "a &lt;![CDATA[b")
    });
    let expected = "<p><![CDATA[one]]> &lt;![CDATA[a &lt;![CDATA[b]]&gt;</p>";
    assert_eq!(output, expected);
    // Without its end, a section cannot be written.
    let input = "<p><![CDATA[hello]]></p>";
    let target = "<bpt id=\"1\">&lt;![CDATA[</bpt>HELLO";
    let (output, issues) = retarget(&filter, input, "hello", target);
    assert_eq!(output, input);
    assert!(issues.contains(&IssueKind::NotWritten), "{issues:?}");
}

/// A translation can have codes with anything in them.
#[test]
fn unknown_codes_do_not_break_the_xml() {
    let rules = RULES.split_once('\n').unwrap().1;
    let html = configured(&format!("global_pcdata_subfilter: okf_html\n{rules}"));
    let inline = with_inline_sections(&format!("inlineCdata: true\n{RULES}"));
    let code = |text: &str| format!("<ph id=\"99\">{text}</ph>");
    for (filter, input, target, expected) in [
        (
            &html,
            "<p>foo</p>",
            code("&lt;![CDATA[") + "a",
            "<p>&lt;![CDATA[a</p>",
        ),
        (
            &inline,
            "<p><![CDATA[foo]]></p>",
            "a".to_owned() + &code("]]&gt;"),
            "<p>a]]&gt;</p>",
        ),
        (
            &html,
            "<p><b title=\"foo\">hello</b></p>",
            code("&quot;") + "a",
            "<p><b title=\"&quot;a\">hello</b></p>",
        ),
        (
            &html,
            "<p><b title='foo'>hello</b></p>",
            code("' title='&gt;&lt;x&gt;") + "a",
            "<p><b title='&apos; title=&apos;>&lt;x>a'>hello</b></p>",
        ),
    ] {
        let (output, issues) = retarget(filter, input, "foo", &target);
        assert_eq!(output, expected);
        assert!(
            issues.contains(&IssueKind::UnknownCode("99".to_owned())),
            "{issues:?}"
        );
    }
}

/// Codes of the code finder are written as they are.
#[test]
fn found_codes_do_not_end_sections() {
    let filter = |rule: &str| {
        XmlStreamFilter::new(
            XmlConfig::from_yaml(&format!(
                "inlineCdata: true\nuseCodeFinder: true
codeFinderRules: \"#v1\\ncount.i=1\\nrule0={rule}\\nsample=\\nuseAllRulesWhenTesting.b=true\"\n{}",
                RULES.replace("{p:", "{'[pq]':")
            ))
            .unwrap(),
        )
        .unwrap()
    };
    let merged = |rule: &str, input: &str, order: &[usize]| {
        let (output, _) = change(&filter(rule), input, |xliff| {
            let start = "<target xml:lang=\"pl\">";
            let (before, target) = xliff.split_at(xliff.rfind(start).unwrap() + start.len());
            let (target, after) = target.split_at(target.find("</target>").unwrap());
            let parts = parts(target);
            let target: String = order.iter().map(|&index| parts[index]).collect();
            format!("{before}{target}{after}")
        });
        output
    };
    let names = r"\\[\\[.*?\\]\\]";
    let output = merged(names, "<p>&gt; [[a]] b</p>", &[1, 0, 2]);
    assert_eq!(output, "<p>[[a]]&gt;  b</p>");
    let output = merged(names, "<p><![CDATA[>[[a]]b]]></p>", &[0, 2, 1, 3, 4]);
    assert_eq!(output, "<p><![CDATA[[[a]]]]><![CDATA[>b]]></p>");
    let greater = "(>|&gt;)";
    let output = merged(greater, "<p>a > ]]</p>", &[0, 2, 1]);
    assert_eq!(output, "<p>a  ]]<![CDATA[]]>></p>");

    let braces = r"\\{.*?\\}";
    let input = "<p><![CDATA[one]]> {<b>bold</b>}</p>";
    let output = merged(braces, input, &[0, 1, 3, 4, 2]);
    assert_eq!(output, "<p><![CDATA[one ]]>{<b>bold</b>}<![CDATA[]]></p>");
    // The code has the start of another unit.
    let input = "<p>a {<q><span>b} c</span></q></p>";
    let output = merged(braces, input, &[0, 1, 1, 2]);
    assert_eq!(output, "<p>a  c{<q><span>b}</span></q></p>");
    // What looks like a section is in a comment.
    let input = "<p>{a <!-- <![CDATA[ --> b} two</p>";
    let (output, _) = change(&filter(braces), input, |xliff| {
        xliff.replace(" two", " &amp; &lt;")
    });
    assert_eq!(output, "<p>{a <!-- <![CDATA[ --> b} &amp; &lt;</p>");
    // One section inside another.
    let input = "<p><![CDATA[one]]> <![CDATA[two]]> {x}</p>";
    let output = merged(braces, input, &[0, 1, 4, 8, 5, 6, 2, 3, 7]);
    assert_eq!(
        output,
        "<p><![CDATA[one]]><![CDATA[]]>{x}<![CDATA[two]]><![CDATA[]]>  </p>"
    );
}

#[test]
fn a_tag_with_many_texts_stays_a_tag() {
    let filter = configured(&format!(
        "global_pcdata_subfilter: okf_html\n{}",
        RULES.replace("title:", "'[a-f]':")
    ));
    let input = "<p>one <u a=\"1a\" b=\"2a\" c=\"3a\" d=\"4a\" e=\"5a\"/> two</p>";
    let (output, report) = change(&filter, input, |xliff| {
        let xliff = xliff.replace(">3a</target>", ">3b</target>");
        let xliff = xliff.replace("\"pl\">one ", "\"pl\">1 ");
        xliff.replace(" two</target>", " 2</target>")
    });
    let expected = input.replace("3a", "3b").replace("one", "1");
    assert_eq!(output, expected.replace("two", "2"));
    assert_eq!(report.issues, []);
}

#[test]
fn an_empty_group_does_not_keep_codes_in_order() {
    let filter = configured(RULES);
    let input = "<p><b>one</b> <i>two</i> <list title=\"t\"/> <u>x</u> <b>y</b></p>";
    let (output, report) = change(&filter, input, |xliff| {
        let start = xliff.rfind("<target xml:lang=\"pl\">").unwrap();
        let (before, target) = xliff.split_at(start);
        let [one, two] =
            [(1, "b", "one"), (2, "i", "two")].map(|(id, tag, text)| pair(id, tag, text));
        assert!(target.contains(&one) && target.contains(&two), "{target}");
        let target = target
            .replace(&one, "@")
            .replace(&two, &one)
            .replace('@', &two);
        before.to_owned() + &target
    });
    assert_eq!(
        output,
        "<p><i>two</i> <b>one</b> <list title=\"t\"/> <u>x</u> <b>y</b></p>"
    );
    assert_eq!(report.issues, []);
}

/// A document can only have text in its root element.
#[test]
fn nothing_leaves_the_root_element() {
    let rules = RULES.replace("[biu]", "[biur]");
    let plain = configured(&rules);
    let input = "<!-- c --><r>one <p>two</p> <b>three</b></r><?x?>";
    let xliff = to_xliff(&plain, input, "x.xml", None);
    let root = |text: &str| pair(1, "r", text) + "<ph id=\"3\">&lt;?x?></ph>";
    let bold = pair(2, "b", "three");
    assert!(xliff.contains(&root(&format!("one  {bold}"))), "{xliff}");
    let all = "<!-- c --><r>1 three<p>two</p><b></b></r><?x?>";
    for (target, expected, is_misplaced) in [
        (
            root(&format!("{bold} 1")),
            "<!-- c --><r><p>two</p><b>three</b> 1</r><?x?>",
            false,
        ),
        (root("") + "1 " + &bold, all, true),
        ("1 ".to_owned() + &root(&bold), all, true),
        (root(&format!("1 {}", root(&bold))), all, true),
    ] {
        let (output, issues) = retarget(&plain, input, "one", &target);
        assert_eq!(output, expected);
        assert_eq!(issues.contains(&IssueKind::MisplacedCodes), is_misplaced);
    }
    let input = "<!-- c --><r/>";
    let (output, issues) = retarget(&plain, input, "r/>", "<ph id=\"1\">&lt;r/></ph>1");
    assert_eq!(output, input);
    assert_eq!(issues, [IssueKind::NotWritten]);
}

#[test]
fn characters_that_xml_does_not_have_are_left_out() {
    let html = format!("global_pcdata_subfilter: okf_html\n{RULES}");
    // Only a subfilter knows where codes can go when there are others.
    for (filter, text) in [
        (configured(RULES), "two<b></b>"),
        (configured(&html), "<b>two</b>"),
    ] {
        let input = "<p title=\"x\">one <b>two</b></p>";
        let bold = pair(1, "b", "t&#2;wo");
        let (output, issues) = retarget(&filter, input, "one", &format!("&#1;1&#xFFFE; {bold}"));
        assert_eq!(output, "<p title=\"x\">1 <b>two</b></p>");
        assert_eq!(issues, [IssueKind::LostCharacters]);
        let code = "1 <ph id=\"99\">&#1;</ph>".to_owned() + &pair(1, "b", "two");
        let (output, issues) = retarget(&filter, input, "one", &code);
        assert_eq!(output, format!("<p title=\"x\">1 {text}</p>"));
        assert!(issues.contains(&IssueKind::LostCharacters), "{issues:?}");
    }
}

/// An inner document can end in the middle of a tag of the outer one.
#[test]
fn edits_do_not_cut_through_tags() {
    let filter = configured(&format!(
        "global_pcdata_subfilter: okf_html-wellFormed\n{RULES}"
    ));
    for input in [
        "<p>a &lt;![CDATA[ <!--]]>--> word here</p>",
        "<p>a &lt;![CDATA[ <?pi ]]> word ?> here</p>",
        "<p>&lt;b title=\"<i class=\"> word here\">text</i></p>",
    ] {
        let (output, report) = change(&filter, input, |xliff| xliff.replace("word", "WORD"));
        assert_eq!(output, input);
        assert!(
            report
                .issues
                .iter()
                .any(|issue| issue.kind == IssueKind::NotWritten)
        );
    }
    let input = "<p><i>a &lt;![CDATA[ word </i> tail ]]&gt; z</p>";
    let (output, _) = change(&filter, input, |xliff| {
        let (before, target) = xliff.split_at(xliff.rfind("word").unwrap());
        before.to_owned() + &target.replace("word", "WORD")
    });
    assert_eq!(output, input.replace("word", "WORD"));
}

/// `·` is a part of names in XML, but the parser that Okapi uses does not know that.
#[test]
fn names_can_have_all_characters_of_xml() {
    let config = "elements: {p: {ruleTypes: [TEXTUNIT]}, b: {ruleTypes: [INLINE]}}";
    let filter = configured(config);
    for input in [
        "<r><p>word <b a·b=\"1\">see</b></p></r>",
        "<r><p>word <a·b>see</a·b></p></r>",
        "<!DOCTYPE p [<!ENTITY a·b \"x\">]><p>&a·b; word</p>",
    ] {
        for subfilter in ["", "\nglobal_pcdata_subfilter: okf_html-wellFormed"] {
            let filter = configured(&format!("{config}{subfilter}"));
            let words = [("word", "1"), ("see", "2")];
            let (output, report) = change(&filter, input, |xliff| with_words(xliff, &words));
            assert_eq!(output, input.replace("word", "1").replace("see", "2"));
            assert_eq!(report.issues, []);
        }
    }
    // These are no references.
    let input = "<p>one</p>";
    let (output, _) = retarget(&filter, input, "one", "&amp;#; &amp;#xg; &amp;·a;");
    assert_eq!(output, "<p>&amp;#; &amp;#xg; &amp;·a;</p>");
}

/// The filter reads any XML, and finds texts where a document cannot have others.
#[test]
fn documents_do_not_break_around_a_text() {
    // This is what the parser of the original makes of these.
    for (input, source, target) in [
        (
            "<!DOCTYPE r [<!-- [optional] -->\n<!ENTITY e \"x\">\n]>\n<r><p>word</p></r>",
            "]&gt;",
            "]&gt; ",
        ),
        (
            "<r><script><![CDATA[</script>]]><b>hello</b></script></r>",
            "&lt;![CDATA[",
            "X",
        ),
    ] {
        let filter = configured("");
        let (output, issues) = retarget(&filter, input, source, target);
        assert_eq!((&*output, &*issues), (input, &[IssueKind::NotWritten][..]));
        // The other units are written.
        let words = [(source, target), ("word", "1"), ("hello", "1")];
        let (output, report) = change(&filter, input, |xliff| with_words(xliff, &words));
        assert_eq!(output, input.replace("word", "1").replace("hello", "1"));
        assert_eq!(report.issues.len(), 1);
    }
    // The document type stays as it is, even if it would still have an end.
    let quotes = "quoteModeDefined: true\nquoteMode: 0";
    for (config, input, source, target) in [
        (
            "",
            "<!DOCTYPE r [<!-- [optional] -->\n<!ENTITY e \"x\">\n]>\n<r><p>word</p></r>",
            "]&gt;",
            "BROKEN ] >",
        ),
        (
            quotes,
            "<!DOCTYPE r SYSTEM 'a>b'><r><p>word</p></r>",
            "b'>",
            "b' GARBAGE >",
        ),
        (
            quotes,
            "<!DOCTYPE r [<!ENTITY e 'a]>b'>]><r><p>word</p></r>",
            "b'>]&gt;",
            "b' GARBAGE > ] >",
        ),
    ] {
        let (output, issues) = retarget(&configured(config), input, source, target);
        assert_eq!((&*output, &*issues), (input, &[IssueKind::NotWritten][..]));
    }
    // A document that is broken before can be so after.
    let filter = configured("");
    let input = "<r><p>word</p><p>two</r>";
    let (output, report) = change(&filter, input, |xliff| with_words(xliff, &[("word", "1")]));
    assert_eq!(output, input.replace("word", "1"));
    assert_eq!(report.issues, []);
}

/// Only the units whose changes are left out are reported, also if they are in one text.
#[test]
fn reports_name_the_units_that_were_left_out() {
    let texts = "elements: {script: {ruleTypes: [TEXTUNIT]}}\nglobal_pcdata_subfilter: okf_html";
    let filter = configured(texts);
    let input = "<r><script><p>hello</p><![CDATA[</script>]]><b>world</b></script></r>";
    let words = [("&lt;![CDATA[", "BROKEN"), ("hello", "HELLO")];
    let (output, report) = change(&filter, input, |xliff| with_words(xliff, &words));
    assert_eq!(output, input.replace("hello", "HELLO"));
    let issues = report.issues.iter();
    let issues: Vec<_> = issues
        .map(|issue| (issue.unit.to_string(), issue.kind.clone()))
        .collect();
    assert_eq!(issues, [("tu1_sf1_tu2".to_owned(), IssueKind::NotWritten)]);

    // The first one would put text before the root element.
    let both = "global_cdata_subfilter: okf_html\nglobal_pcdata_subfilter: okf_html";
    let rules = "elements: {p: {ruleTypes: [TEXTUNIT]}, b: {ruleTypes: [INLINE]}}";
    let filter = configured(&format!("{both}\n{rules}"));
    let input = "<b>&lt;p&gt;one&lt;/p&gt;<p>two <![CDATA[three]]></p></b>";
    let (output, report) = change(&filter, input, |xliff| {
        let target = "<target xml:lang=\"pl\"><it";
        with_words(xliff, &[("one", "1")]).replacen(target, &target.replace("<it", "X <it"), 1)
    });
    assert_eq!(output, input.replace("one", "1"));
    let issues = report.issues.iter();
    let issues: Vec<_> = issues.map(|issue| &issue.kind).collect();
    assert!(issues.contains(&&IssueKind::NotWritten), "{issues:?}");
}

/// The documents inside another are checked as well.
#[test]
fn inner_documents_do_not_break() {
    let inner = |_: &str| -> Result<Subfilter, FilterError> {
        let config = XmlConfig::from_yaml("{}").unwrap();
        Ok(Arc::new(XmlStreamFilter::new(config).unwrap()))
    };
    let config = XmlConfig::from_yaml("global_cdata_subfilter: x").unwrap();
    let filter = XmlStreamFilter::with_subfilters(config, inner).unwrap();
    let input = "<r><![CDATA[<r><script><!-- </script> --><b>hello</b></script></r>]]></r>";
    let words = [("&lt;!--", "BROKEN"), ("hello", "HELLO")];
    let (output, report) = change(&filter, input, |xliff| with_words(xliff, &words));
    assert_eq!(output, input.replace("hello", "HELLO"));
    let kinds: Vec<_> = report.issues.iter().map(|issue| &issue.kind).collect();
    assert_eq!(kinds, [&IssueKind::NotWritten]);
}

/// A subfilter can write the characters and spaces of a tag in another way.
#[test]
fn tags_that_a_subfilter_reads_as_text_stay_tags() {
    let rules = "attributes: {title: {ruleTypes: [ATTRIBUTE_TRANS]}, alt: {ruleTypes: [ATTRIBUTE_TRANS]}}
elements: {p: {ruleTypes: [TEXTUNIT]}, b: {ruleTypes: [INLINE]}, image: {ruleTypes: [INLINE]}, a·b: {ruleTypes: [INLINE]}, é: {ruleTypes: [INLINE]}, 𐀀: {ruleTypes: [INLINE]}}
global_pcdata_subfilter: okf_html";
    let words = ["see", "bold", "word", "tip", "end"].map(|word| (word, word.to_uppercase()));
    let words: Vec<_> = words
        .iter()
        .map(|(word, new)| (*word, new.as_str()))
        .collect();
    for input in [
        "<p>&lt;img alt=\"see <image id='a&amp;b' alt='bold'/>\"&gt; word</p>",
        "<p>&lt;img alt=\"see <image id='&#233;é&amp;amp;lt; >' alt='bold'/>\"&gt; word</p>",
        "<p>&lt;img alt=\"see <image  alt='bold'/>\"&gt; word</p>",
        "<p>&lt;img alt=\"see <b id='a&amp;b'>bold</b>\"&gt; word</p>",
        "<p>&lt;img alt=\"see <b  title='tip'>bold</b>\"&gt; word</p>",
        "<p>word <a·b title=\"tip\"/> end</p>",
        "<p>word <a·b>see</a·b> end</p>",
        "<p>word <é>see</é> &amp;lt;é&gt; end</p>",
        "<p>word <𐀀>see</𐀀> end</p>",
    ] {
        let expected = words.iter().fold(input.to_owned(), |text, (word, new)| {
            text.replace(word, new)
        });
        let html = configured(rules);
        // Its rule cuts the text of an attribute into parts.
        let finder = "useCodeFinder: true
codeFinderRules: \"#v1\\ncount.i=1\\nrule0=\\\\{[a-z]+\\\\}\"
elements: {img: {ruleTypes: [INLINE], translatableAttributes: [alt]}}";
        let find = |_: &str| -> Result<Subfilter, FilterError> {
            Ok(Arc::new(HtmlFilter::new(
                Config::from_yaml(finder).unwrap(),
            )))
        };
        let with_codes =
            XmlStreamFilter::with_subfilters(XmlConfig::from_yaml(rules).unwrap(), find).unwrap();
        for (filter, code) in [(html, "see"), (with_codes, "see {x}")] {
            let (output, report) = change(&filter, &input.replace("see", code), |xliff| {
                with_words(xliff, &words)
            });
            assert_eq!(output, expected.replace("SEE", &code.replace("see", "SEE")));
            assert_eq!(report.issues, []);
        }
    }
}

const ANY_TAGS: &str = "attributes: {'title|alt|a[1-4]': {ruleTypes: [ATTRIBUTE_TRANS]}}
elements: {p: {ruleTypes: [TEXTUNIT]}, '[bci]|image|a·b': {ruleTypes: [INLINE]}}
global_pcdata_subfilter: okf_html";

/// The mark of a group has tags of its own, which the text around it does not get.
#[test]
fn groups_next_to_unread_tags_do_not_matter() {
    let filter = configured(&ANY_TAGS.replace("p: {", "list: {ruleTypes: [GROUP]}, p: {"));
    let input = "<r><p>one <a·b>two</a·b><list>k</list></p></r>";
    let (output, report) = change(&filter, input, |xliff| with_words(xliff, &[("two", "TWO")]));
    assert_eq!(report.issues, []);
    assert_eq!(output, input.replace("two", "TWO"));
}

/// A subfilter writes references in tags in another way, also in such that XML has a reason for.
#[test]
fn references_in_tags_do_not_matter() {
    let words = ["see", "bold", "word", "tip", "end"].map(|word| (word, word.to_uppercase()));
    let words = words.each_ref().map(|(word, new)| (*word, new.as_str()));
    let values = [
        "a&#32;b",
        "a&#x20;b",
        "a&#9;b",
        "a&#10;b",
        "a&#13; b",
        "&#38;lt;",
        "&#x26;#38;gt;",
        "&apos;&gt;",
        "&apos;>",
        "&apos;&lt;",
        "&apos;x=",
        "&#39;/>",
        "&amp;apos;",
        "&amp;#38;",
        "[#$tu2]",
        "&#38;&#108;&#116;;",
        "&lt;b>",
        "&#xA0;;",
        "😀&amp;copy;",
    ];
    for value in values {
        for input in [
            format!("<p>&lt;img alt=\"see <image id='{value}'/>\"&gt; word</p>"),
            format!("<p>&lt;img alt=\"see <b id='{value}'>bold</b>\"&gt; word</p>"),
            format!("<p>&lt;img alt=\"see <b id='{value}' title='tip'/> end\"&gt; word</p>"),
            format!("<p>word <a·b id='{value}'/> and <c id='y'/> end</p>"),
            format!("<p>word <a·b id='{value}'>bold</a·b> end</p>"),
            format!(
                "<p>&lt;img alt=\"see &lt;i a='&lt;i b=&amp;quot;<b id='{value}'/>&amp;quot;>'>\"&gt;</p>"
            ),
        ] {
            let filter = configured(ANY_TAGS);
            let (output, report) = change(&filter, &input, |xliff| with_words(xliff, &words));
            assert_eq!(report.issues, [], "{input}");
            // The text around them can have other references.
            let tags = |text: &str| {
                let tags = text.split('<').skip(1).map(|tag| {
                    let end = tag
                        .find(&format!("{value}'"))
                        .map_or(0, |at| at + value.len());
                    let end = end + tag[end..].find('>').unwrap();
                    tag[..end].to_owned()
                });
                tags.collect::<Vec<_>>()
            };
            assert_eq!(
                tags(&output),
                tags(&input.replace("tip", "TIP")),
                "{output}"
            );
            for word in ["see", "bold", "word", "tip", "end"] {
                assert!(!output.contains(word), "{output}");
            }
        }
    }
}

/// The quote of a tag of the XML can end an attribute of the HTML, which then has half of it.
#[test]
fn tags_are_not_cut() {
    for input in [
        "<p>&lt;img alt=\"see &lt;i a=''&gt;<b id=\"&#xA0;;\"/>\"&gt;</p>",
        "<p>word &lt;img alt=\"see<a·b  id=\"&#39;é\"/>\"&gt;</p>",
    ] {
        let filter = configured(ANY_TAGS);
        let (output, report) = change(&filter, input, |xliff| with_words(xliff, &[("see", "SEE")]));
        assert_eq!(output, input);
        let kinds: Vec<_> = report.issues.iter().map(|issue| &issue.kind).collect();
        assert_eq!(kinds, [&IssueKind::NotWritten]);
    }
}

/// Only text where a tag is can stand for it.
#[test]
fn typed_tags_stay_text() {
    let input = "<p>&lt;img alt=\"see <b>bold</b>\"&gt; word</p>";
    for typed in ["the &lt;b>x&lt;/b> tag", "&lt;b>"] {
        let filter = configured(ANY_TAGS);
        let (output, report) = change(&filter, input, |xliff| {
            with_words(xliff, &[("see", "SEE"), ("word", typed)])
        });
        let typed = typed.replace('>', "&gt;").replace("&lt;", "&amp;lt;");
        let expected = input.replace("see", "SEE").replace("word", &typed);
        assert_eq!(output, expected);
        assert_eq!(report.issues, []);
    }
}

/// Tags that differ in whitespace are not the same.
#[test]
fn tags_with_other_whitespace_can_be_swapped() {
    let input = "<p>&lt;img alt=\"one <i c='d e'/> two <i c='de'/>\"&gt; word</p>";
    let (output, report) = change(&configured(ANY_TAGS), input, |xliff| {
        let swapped = xliff.replace("d e'", "D'").replace("de'", "d e'");
        let swapped = swapped.replace("D'", "de'");
        // Only in the targets.
        let sources = xliff.split_inclusive("</source>");
        let targets = swapped.split_inclusive("</source>");
        let mut both = String::new();
        for (old, new) in sources.zip(targets) {
            let source = old.find("<source").unwrap_or(old.len());
            let new_source = new.find("<source").unwrap_or(new.len());
            both.push_str(&new[..new_source]);
            both.push_str(&old[source..]);
        }
        both
    });
    assert_eq!(
        output,
        "<p>&lt;img alt=\"one <i c='de'/> two <i c='d e'/>\"&gt; word</p>"
    );
    assert_eq!(report.issues, []);
}

/// HTML in a text can have an attribute with tags of the XML.
#[test]
fn tags_in_escaped_attributes_stay_tags() {
    let html = format!("global_pcdata_subfilter: okf_html\n{RULES}");
    let attributes = html.replace("title:", "alt:").replace("[biu]", "b|image");
    for (config, input, expected) in [
        (
            &html,
            "<p>&lt;img alt=\"see <b>bold</b>\"&gt; word</p>",
            "<p>&lt;img alt=\"SEE <b>BOLD</b>\"&gt; WORD</p>",
        ),
        (
            &attributes,
            "<p>&lt;img alt=\"see <image alt='bold'/>\"&gt; word</p>",
            "<p>&lt;img alt=\"SEE <image alt='BOLD'/>\"&gt; WORD</p>",
        ),
        (
            &html,
            "<p>&lt;img alt=\"see &lt;b> <b>bold</b>\"&gt; word</p>",
            "<p>&lt;img alt=\"SEE &amp;lt;b&gt; <b>BOLD</b>\"&gt; WORD</p>",
        ),
    ] {
        let filter = configured(config);
        let (output, report) = change(&filter, input, |xliff| {
            with_words(xliff, &[("see", "SEE"), ("bold", "BOLD"), ("word", "WORD")])
        });
        assert_eq!(output, expected);
        assert_eq!(report.issues, []);
    }
    // Without its tag, the text of an attribute would have no place.
    let filter = configured(&attributes);
    let input = "<p>&lt;img alt=\"see <b alt='bold'>x</b>\"&gt;</p>";
    let (output, issues) = retarget(&filter, input, "see", "see &lt;b [#$tu2]>x");
    assert_eq!(output, input);
    assert!(issues.contains(&IssueKind::NotWritten), "{issues:?}");
}

/// `[#$tu1]` names a part of the outer document only inside one.
#[test]
fn html_has_no_marks_of_its_own() {
    let html = HtmlFilter::default();
    let input = "<p>a <b [#$tu1]>b</b></p>";
    let plain = input.replace("[#$tu1]", "[#$tuX]");
    let xliff = |input: &str| to_xliff(&html, input, "x.html", None);
    assert_eq!(xliff(input).replace("[#$tu1]", "[#$tuX]"), xliff(&plain));
}

/// A mark can stand for a large part of the document.
#[test]
fn a_repeated_mark_does_not_take_much_memory() {
    let filter = configured(&format!("global_pcdata_subfilter: okf_html\n{RULES}"));
    let list = "<p>item</p>".repeat(20_000);
    let input = format!("<p>word <list>{list}</list> here</p>");
    let xliff = to_xliff(&filter, &input, "x.xml", None);
    let mark = "[#$sg1]";
    assert!(xliff.contains(mark));
    let changed = read(&xliff.replace(mark, &mark.repeat(20_000))).unwrap();
    let start = std::time::Instant::now();
    let result = merge(&filter, &input, &changed);
    assert!(matches!(result, Err(FilterError::TooLarge)));
    assert!(start.elapsed().as_secs() < 10);
}

/// Replaces words in all targets.
fn with_words(xliff: &str, words: &[(&str, &str)]) -> String {
    let mut parts = xliff.split("<target ");
    let start = parts.next().unwrap().to_owned();
    parts.fold(start, |changed, part| {
        let (target, rest) = part.split_once("</target>").unwrap();
        let replace = |text: String, (word, new): &(&str, &str)| text.replace(word, new);
        let target = words.iter().fold(target.to_owned(), replace);
        changed + "<target " + &target + "</target>" + rest
    })
}

/// Merges what `change` makes of the XLIFF.
fn change(
    filter: &XmlStreamFilter,
    input: &str,
    change: impl FnOnce(&str) -> String,
) -> (String, MergeReport) {
    let xliff = change(&to_xliff(filter, input, "x.xml", None));
    merge(filter, input, &read(&xliff).unwrap()).unwrap()
}

/// The texts and codes of a target. Both ends of a pair are codes of their own.
fn parts(target: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = target;
    while let Some(start) = rest.find('<') {
        let name = rest[start + 1..].split(' ').next().unwrap();
        let end = format!("</{name}>");
        let end = rest.find(&end).unwrap() + end.len();
        parts.extend([&rest[..start], &rest[start..end]]);
        rest = &rest[end..];
    }
    parts.push(rest);
    parts.retain(|part| !part.is_empty());
    parts
}

/// Whether each element ends inside the one it begins in.
fn is_well_formed(xml: &str) -> bool {
    let mut open = Vec::new();
    for tag in xml.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap();
        match tag.strip_prefix('/') {
            Some(name) if open.pop() != Some(name) => return false,
            None if !tag.ends_with('/') => open.push(tag.split(' ').next().unwrap()),
            _ => {}
        }
    }
    open.is_empty()
}

/// Every code or text of a target goes to every other place, or is lost.
#[test]
fn well_formed_documents_stay_so() {
    let rules = "attributes: {title: {ruleTypes: [ATTRIBUTE_TRANS]}}
elements: {'[pq]': {ruleTypes: [TEXTUNIT]}, '[biu]': {ruleTypes: [INLINE]}, list: {ruleTypes: [GROUP]}}";
    let inputs = [
        "<p>5 <list><list title=\"a\">z</list>a b <i><span>w</span> </i></list>world</p>",
        "<p><u/> <i>z</i> <b> x <q>a <b> <span> y </span> </b></q> </b></p>",
        "<p><i>one <b><span>x</span> y</b> <u>z</u></i> k</p>",
        "<p><b title=\"c\">a <q>b</q></b> <i>c <list>d</list></i> <u/></p>",
    ];
    let mut reported = 0;
    for subfilter in ["", "global_pcdata_subfilter: okf_html\n"] {
        let filter = configured(&format!("{subfilter}{rules}"));
        for input in inputs {
            let xliff = to_xliff(&filter, input, "x.xml", None);
            let start = "<target xml:lang=\"pl\">";
            for (place, _) in xliff.match_indices(start) {
                let (before, target) = xliff.split_at(place + start.len());
                let (target, after) = target.split_at(target.find("</target>").unwrap());
                let parts = parts(target);
                for (from, to) in (0..parts.len()).flat_map(|from| {
                    let places = (0..parts.len()).map(Some).chain([None]);
                    places.map(move |to| (from, to))
                }) {
                    let mut parts = parts.clone();
                    let part = parts.remove(from);
                    if let Some(to) = to {
                        parts.insert(to, part);
                    }
                    let target = parts.concat();
                    let changed = read(&format!("{before}{target}{after}")).unwrap();
                    let (output, report) = merge(&filter, input, &changed).unwrap();
                    assert!(is_well_formed(&output), "{target}\n{output}");
                    reported += usize::from(!report.issues.is_empty());
                }
            }
        }
    }
    assert_ne!(reported, 0);
}

/// Elements can begin and end in different units. Their tags have to stay in order.
#[test]
fn tags_that_cross_are_reported() {
    let config = "elements: {p: {ruleTypes: [TEXTUNIT]}, '[bi]': {ruleTypes: [INLINE]}}";
    let input = "<r><i>one <b><span>x</span> y</b> z</i></r>";
    let close = |id: u8, tag: &str| format!("<it id=\"{id}\" pos=\"close\">&lt;/{tag}></it>");
    let (b, i) = (close(1, "b"), close(2, "i"));
    let source = format!(" y{b} z{i}");
    for config in [
        config.to_owned(),
        format!("{config}\nglobal_pcdata_subfilter: okf_html"),
    ] {
        let filter = configured(&config);
        let xliff = to_xliff(&filter, input, "x.xml", None);
        assert!(xliff.contains(&source), "{xliff}");
        for (target, is_misplaced) in [
            (format!(" Z{b} y{i}"), false),
            (format!(" y{i} z{b}"), true),
        ] {
            let (_, report) = translate(&filter, input, &[(&source, &target)]);
            let issues: Vec<_> = report.issues.iter().map(|issue| &issue.kind).collect();
            let expected: &[_] = if is_misplaced {
                &[&IssueKind::MisplacedCodes]
            } else {
                &[]
            };
            assert_eq!(issues, expected, "{target}");
        }
    }

    let filter = configured(config);
    let input = "<p><b>x</b> <i>y</i></p>";
    let source = format!("{} {}", pair(1, "b", "x"), pair(2, "i", "y"));
    let nested = pair(2, "i", &pair(1, "b", "x"));
    let crossed =
        nested.replacen("<ept id=\"1\">&lt;/b></ept>", "", 1) + "<ept id=\"1\">&lt;/b></ept>";
    for (target, count) in [(nested, 0), (crossed, 1)] {
        let (_, report) = translate(&filter, input, &[(&source, &target)]);
        assert_eq!(report.issues.len(), count, "{target}");
    }

    // In HTML, a lost tag is only reported as such.
    let html = HtmlFilter::default();
    for lost in ["<bpt id=\"1\">&lt;b></bpt>", "<ept id=\"1\">&lt;/b></ept>"] {
        let xliff = to_xliff(&html, input, "x.html", None);
        let (before, target) = xliff.split_at(xliff.find("<target").unwrap());
        let changed = format!("{before}{}", target.replacen(lost, "", 1));
        let (_, report) = merge(&html, input, &read(&changed).unwrap()).unwrap();
        let issues: Vec<_> = report.issues.iter().map(|issue| &issue.kind).collect();
        assert_eq!(issues, [&IssueKind::MissingCode("1".to_owned())]);
    }
}

#[test]
fn languages_change_in_the_inner_document() {
    let filter = simple("global_cdata_subfilter: okf_html");
    let input = "<p><![CDATA[<i lang=\"en\">x</i>]]></p>";
    check(&filter, input, &[], &input.replace("en", "pl"));
}

#[test]
fn subfilters_must_be_known_and_plain() {
    let config = || XmlConfig::from_yaml(TEXTS).unwrap();
    assert_eq!(
        config().text_subfilter.as_deref(),
        Some("okf_html-wellFormed")
    );
    assert!(XmlStreamFilter::new(config()).is_err());
    let nested = |_: &str| -> Result<Subfilter, FilterError> { Ok(Arc::new(configured(SECTIONS))) };
    assert!(XmlStreamFilter::with_subfilters(config(), nested).is_err());
}

/// Deep nesting and many parts must not take more than linear time.
#[test]
fn hostile_input_does_not_take_long() {
    let both = simple("global_cdata_subfilter: okf_html\nglobal_pcdata_subfilter: okf_html");
    let none = simple("");
    let repeat = |text: &str| format!("<p>{}</p>", text.repeat(2_000));
    let inputs = [
        "<p>".repeat(2_000),
        "a<p>".repeat(2_000),
        "<list>x".repeat(2_000),
        repeat("a<p>b</p>"),
        repeat("a<list>b</list>"),
        repeat("<b title='x' id='y'>"),
        repeat("<![CDATA[x"),
        repeat("<![CDATA[x]]>"),
        repeat("&lt;b title='x'&gt;"),
        repeat("<!--"),
        repeat("[#$tu1"),
        repeat("&aé;"),
        (0..2_000).map(|i| format!("&a{i};")).collect::<String>() + "<p></p>",
        format!(
            "<p>{}</p>",
            (0..2_000).map(|i| format!("&a{i};")).collect::<String>()
        ),
        repeat("<p>a<b><i>b</i></b></p>c<b/>"),
        "&a;<p>".repeat(2_000) + &"</p>&a;".repeat(2_000),
        "<p>a<b><span>".repeat(2_000) + &"</span>b</b></p>".repeat(2_000),
        "&a;<b><p>&amp;".repeat(2_000) + &"&amp;</p></b>".repeat(2_000),
        repeat("[#$sg1]<list/>"),
        repeat("<li>a</li>&lt;p&gt;b"),
    ];
    let check = |filter: &XmlStreamFilter, input: &str| {
        let mut events = 0;
        let mut count = |_: Event<'_>| events += 1;
        filter.extract(input, &mut count).unwrap();
        assert!(events > 0);
        let xliff = to_xliff(filter, input, "x.xml", None);
        let xliff = xliff.replace("</target>", "!</target>");
        merge(filter, input, &read(&xliff).unwrap()).unwrap();
    };
    std::thread::scope(|scope| {
        for filter in [&both, &none] {
            for inputs in inputs.chunks(5) {
                scope.spawn(|| inputs.iter().for_each(|input| check(filter, input)));
            }
        }
    });
}
