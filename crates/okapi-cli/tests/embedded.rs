//! HTML in JSON strings, checked against files written by Tikal.

use std::sync::Arc;

use okapi_core::{
    Embedding, Escaper, Event, Filter, FilterError, IssueKind, MergeReport, Output, Params,
    TextFragment, TextUnit, merge,
};
use okapi_html::{HtmlFilter, XmlConfig, XmlStreamFilter};
use okapi_json::{Config, JsonFilter};
use okapi_xliff::{Options, extract, read};

const INPUT: &str = include_str!("golden/embedded.json");
const STRUCTURE: &str = include_str!("../../../oracle/configs/okf_html@structure.fprm");

fn filter_with(config: &str, html: okapi_html::Config) -> JsonFilter {
    let config = Config::from_params(&Params::parse(config)).unwrap();
    JsonFilter::with_subfilter(config, Arc::new(HtmlFilter::new(html))).unwrap()
}

fn filter(config: &str) -> JsonFilter {
    filter_with(config, okapi_html::Config::html())
}

fn to_xliff(filter: &JsonFilter, input: &str, config_id: Option<&str>) -> String {
    let options = Options {
        original: "embedded.json",
        source_language: "en",
        target_language: Some("pl"),
        mime_type: "application/json",
        encoding: "UTF-8",
        config_id,
    };
    extract(filter, input, options).unwrap()
}

/// The XML in a string is checked as a document of its own.
#[test]
fn xml_in_json_does_not_break() {
    let xml = XmlStreamFilter::new(XmlConfig::from_yaml("{}").unwrap()).unwrap();
    let config = Config::from_params(&Params::default()).unwrap();
    let filter = JsonFilter::with_subfilter(config, Arc::new(xml)).unwrap();
    let input = r#"{"doc": "<r><script><![CDATA[</script>]]><b>hello</b></script></r>"}"#;
    let xliff = to_xliff(&filter, input, None);
    let target = |text: &str| format!("<target xml:lang=\"pl\">{text}");
    let xliff = xliff.replace(&target("&lt;![CDATA["), &target("BROKEN"));
    let xliff = xliff.replace(&target("hello"), &target("1"));
    let (output, report) = merge(&filter, input, &read(&xliff).unwrap()).unwrap();
    assert_eq!(output, input.replace("hello", "1"));
    let kinds: Vec<_> = report.issues.iter().map(|issue| &issue.kind).collect();
    assert_eq!(kinds, [&IssueKind::NotWritten]);
}

/// Extracts `input`, replaces some texts in the targets and merges it back.
fn translate(config: &str, input: &str, texts: &[(&str, &str)]) -> (String, MergeReport) {
    let filter = filter(config);
    let mut xliff = to_xliff(&filter, input, None);
    for (from, to) in texts {
        let target = |text: &str| format!("<target xml:lang=\"pl\">{text}</target>");
        assert!(xliff.contains(&target(from)), "{from} is not in {xliff}");
        xliff = xliff.replace(&target(from), &target(to));
    }
    merge(&filter, input, &read(&xliff).unwrap()).unwrap()
}

fn translated(config: &str, input: &str, texts: &[(&str, &str)]) -> String {
    let (output, report) = translate(config, input, texts);
    assert_eq!(report.issues, []);
    output
}

fn units(config: &str, input: &str) -> Vec<TextUnit<'static>> {
    let mut units = Vec::new();
    let mut sink = |event: Event<'_>| {
        if let Event::TextUnit(unit) = event {
            units.push(unit.into_owned());
        }
    };
    filter(config).extract(input, &mut sink).unwrap();
    units
}

#[test]
fn the_xliff_is_the_one_tikal_writes() {
    let config = include_str!("../../../oracle/configs/okf_json@html.fprm");
    assert_eq!(
        to_xliff(&filter(config), INPUT, Some("okf_json@html.fprm")),
        include_str!("golden/embedded.html.xlf")
    );
    let config = include_str!("../../../oracle/configs/okf_json@embedded.fprm");
    let html = okapi_html::Config::from_yaml(STRUCTURE).unwrap();
    assert_eq!(
        to_xliff(
            &filter_with(config, html),
            INPUT,
            Some("okf_json@embedded.fprm")
        ),
        include_str!("golden/embedded.embedded.xlf")
    );
}

#[test]
fn an_unchanged_translation_gives_back_the_same_bytes() {
    for config in ["", "extractIsolatedStrings.b=true"] {
        assert_eq!(translated(config, INPUT, &[]), INPUT);
    }
}

/// The names, identifiers and texts that Okapi's `JSONFilterTest` expects.
#[test]
fn units_as_in_the_tests_of_okapi() {
    let input = r#"{ "key1" : "<p>Hello, \t \"<i>crazy</i>\" \b world & friends!\n\n<\/p> \n!" }"#;
    let found = units("", input);
    assert_eq!(found[0].id.to_string(), "sg1_sf1_tu1");
    assert_eq!(found[0].name.as_deref(), Some("key1_1"));
    // The control character is a code here, see the documentation of okapi-html.
    assert_eq!(found[0].source.text, "Hello, \"crazy\"  world & friends!");

    let input = "{ \"key1\" : \"What is (and 'isn’t) special about science\" }";
    let found = units("useKeyAsName.b=false", input);
    assert_eq!(found[0].name, None);
    assert_eq!(
        found[0].source.text,
        "What is (and 'isn’t) special about science"
    );
}

#[test]
fn rules_say_what_the_subfilter_reads() {
    let input = r#"{ "key1": "Cats & <b>Dogs</b>", "key2": "Cats & <b>Dogs</b>" }"#;
    let units = units("subfilterRules=key2", input);
    assert_eq!(units[0].source.text, "Cats & <b>Dogs</b>");
    assert_eq!(units[1].source.text, "Cats & Dogs");
    assert_eq!(units[1].source.codes.len(), 2);
}

#[test]
fn a_code_finder_turns_the_subfilter_off() {
    let config = "subfilter=okf_html\nuseCodeFinder.b=true\ncodeFinderRules.count.i=0";
    assert_eq!(
        units(config, r#"{"a": "<b>x</b>"}"#)[0].source.text,
        "<b>x</b>"
    );
}

#[test]
fn only_translated_text_changes() {
    let input = r#"{ "a" : "<P  title=\"T\">One<\/P>\r\n<p>caf\u00e9 \/ x</p>" , // c
  'b': '<a href=\'/\'>It\'s</a>' }"#;
    let output = translated(
        "",
        input,
        &[
            ("T", "\"Ż\" / \\"),
            ("One", "1 &lt; 2\n3"),
            (
                "<bpt id=\"1\">[#$sg1_sf2_dp1]</bpt>It's<ept id=\"1\">&lt;/a></ept>",
                "To <bpt id=\"1\"/>'x'<ept id=\"1\"/>",
            ),
        ],
    );
    assert_eq!(
        output,
        r#"{ "a" : "<P  title=\"&quot;Ż&quot; \/ \\\">1 &lt; 2\r\n3<\/P>\r\n<p>caf\u00e9 \/ x</p>" , // c
  'b': 'To <a href=\'\/\'>&#39;x&#39;<\/a>' }"#
    );
}

#[test]
fn units_can_be_inside_the_codes_of_others() {
    let input = r#"{"a": "x <img alt=\"\ud83d\ude00\" src=\"\/\"> y"}"#;
    let code = "<ph id=\"1\">[#$sg1_sf1_dp1]</ph>";
    let (from, to) = (format!("x {code} y"), format!("{code} z"));
    assert_eq!(
        translated("", input, &[("😀", "é"), (&from, &to)]),
        r#"{"a": "<img alt=\"é\" src=\"\/\"> z"}"#
    );
    // Only the attribute is written again.
    assert_eq!(
        translated("", input, &[("😀", "é")]),
        r#"{"a": "x <img alt=\"é\" src=\"\/\"> y"}"#
    );
}

#[test]
fn languages_change_in_the_inner_document() {
    let input = r#"{"a": "<p lang='en'>x</p>", "b": "en"}"#;
    assert_eq!(
        translated("", input, &[]),
        r#"{"a": "<p lang='pl'>x</p>", "b": "en"}"#
    );
}

#[test]
fn what_json_cannot_hold_as_text_survives() {
    let input = r#"{"a": "<p>x\u0001y</p><p>\ud800</p>"}"#;
    let code = "<ph id=\"1\">&amp;#1;</ph>";
    let (from, to) = (format!("x{code}y"), format!("{code}z"));
    assert_eq!(
        translated("", input, &[(&from, &to)]),
        r#"{"a": "<p>\u0001z</p><p>\ud800</p>"}"#
    );
    // Half a character is not text, so it is lost where the text changes.
    assert_eq!(
        translated("", input, &[("\u{fffd}", "\u{fffd}!")]),
        r#"{"a": "<p>x\u0001y</p><p>�!</p>"}"#
    );
}

#[test]
fn codes_that_repeat_too_much_are_refused_across_documents() {
    let text = "x".repeat(60_000);
    let value = format!("\"a<font class='{text}'>b\"");
    let input = format!("{{\"a\": {value}, \"b\": {value}}}");
    let filter = filter("");
    let xliff = to_xliff(&filter, &input, None);
    let start = xliff.find("<it ").unwrap();
    let code = &xliff[start..xliff.find("</it>").unwrap() + 5];
    // Each document stays below the limit, but both together do not.
    let many = "<it id=\"1\" pos=\"open\"/>".repeat(100);
    let xliff = xliff.replace(&format!("a{code}b</target>"), &format!("a{many}b</target>"));
    let translations = read(&xliff).unwrap();
    let result = merge(&filter, &input, &translations);
    assert_eq!(result, Err(FilterError::TooLarge));
    let one = format!("{{\"a\": {value}}}");
    assert!(merge(&filter, &one, &translations).is_ok());
}

/// A filter that does not keep to the rules for inner documents.
struct Careless {
    json: JsonFilter,
    has_embedding: bool,
}

impl Filter for Careless {
    fn id(&self) -> &'static str {
        "careless"
    }

    fn mime_type(&self) -> &'static str {
        self.json.mime_type()
    }

    fn extract<'a>(
        &self,
        input: &'a str,
        sink: &mut dyn FnMut(Event<'a>),
    ) -> Result<(), FilterError> {
        self.json.extract(input, &mut |event| match event {
            Event::EndSubdocument => {}
            event => sink(event),
        })
    }

    fn embedding(&self) -> Option<&dyn Embedding> {
        self.json.embedding().filter(|_| self.has_embedding)
    }

    fn encode(
        &self,
        input: &str,
        unit: &TextUnit<'_>,
        target: &TextFragment<'_>,
        output: &mut Output<'_>,
    ) {
        self.json.encode(input, unit, target, output);
    }

    fn escaper<'d>(&self, document: &'d str) -> Escaper<'d> {
        self.json.escaper(document)
    }
}

#[test]
fn mistakes_of_a_filter_do_not_lose_the_document() {
    let input = r#"{"a": "<p>one</p>"}"#;
    let merged = |has_embedding| {
        let json = filter("");
        let xliff = to_xliff(&json, input, None).replace(">one</target>", ">jeden</target>");
        let careless = Careless {
            json,
            has_embedding,
        };
        merge(&careless, input, &read(&xliff).unwrap())
    };
    assert_eq!(merged(true).unwrap().0, r#"{"a": "<p>jeden</p>"}"#);
    assert!(matches!(merged(false), Err(FilterError::Unsupported(_))));
}
