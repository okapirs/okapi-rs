//! XML and DITA to XLIFF and back, checked against files written by Tikal.

use std::sync::Arc;

use okapi_core::{Encoding, Event, Filter, FilterError, MergeReport, decode, merge};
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

fn to_xliff(filter: &XmlStreamFilter, input: &str, name: &str, config: Option<&str>) -> String {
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
    let expected = "<p>3 three <b title=\"four\" id=\"i\">5</b><list><p>two</p></list>\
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
    let filter = simple("global_cdata_subfilter: okf_html\nglobal_pcdata_subfilter: okf_html");
    let repeat = |text: &str| format!("<p>{}</p>", text.repeat(20_000));
    for input in [
        "<p>".repeat(20_000),
        "a<p>".repeat(20_000),
        "<list>x".repeat(20_000),
        repeat("a<p>b</p>"),
        repeat("a<list>b</list>"),
        repeat("<b title='x' id='y'>"),
        repeat("<![CDATA[x"),
        repeat("<![CDATA[x]]>"),
        repeat("&lt;b title='x'&gt;"),
        repeat("<!--"),
        repeat("[#$tu1"),
        repeat("[#$sg1]<list/>"),
        repeat("<li>a</li>&lt;p&gt;b"),
    ] {
        let mut events = 0;
        let mut count = |_: Event<'_>| events += 1;
        filter.extract(&input, &mut count).unwrap();
        assert!(events > 0);
        let xliff = to_xliff(&filter, &input, "x.xml", None);
        let xliff = xliff.replace("</target>", "!</target>");
        merge(&filter, &input, &read(&xliff).unwrap()).unwrap();
    }
}
