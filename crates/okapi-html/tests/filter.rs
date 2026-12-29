//! Cases from Okapi's own `HtmlSnippetsTest`, and the places where the port differs
//! on purpose.

use okapi_core::{Event, Filter, Part, TextUnit};
use okapi_html::{Config, HtmlFilter};

fn units(config: Config, input: &str) -> Vec<TextUnit<'_>> {
    let mut units = Vec::new();
    let mut sink = |event| {
        if let Event::TextUnit(unit) = event {
            units.push(unit);
        }
    };
    HtmlFilter::new(config).extract(input, &mut sink).unwrap();
    units
}

/// The texts, with the content of a code in square brackets.
fn shown(config: Config, input: &str) -> Vec<String> {
    let show = |unit: &TextUnit<'_>| {
        let parts = unit.source.parts().map(|part| match part {
            Part::Text(text) => text.to_owned(),
            Part::Code(code) => format!("[{}]", code.data),
        });
        parts.collect()
    };
    units(config, input).iter().map(show).collect()
}

#[track_caller]
fn check(input: &str, expected: &[&str]) {
    assert_eq!(shown(Config::html(), input), expected);
}

fn configured(yaml: &str, input: &str) -> Vec<String> {
    shown(Config::from_yaml(yaml).unwrap(), input)
}

#[test]
fn metadata() {
    let input = "<html title=\"Title html\"><meta NAME=\"keywords\" CONTENT=\"Text1\"/>\
         <meta NAME=\"creation_date\" CONTENT=\"May 24, 2001\"/>\
         <meta NAME=\"DESCRIPTION\" CONTENT=\"Text2\"/>\
         <meta NAME=\"twitter:title\" CONTENT=\"Text3\"/>\
         <meta NAME=\"og:site_name\" CONTENT=\"Text7\"/><p>Text8</p>";
    check(
        input,
        &["Title html", "Text1", "Text2", "Text3", "Text7", "Text8"],
    );
}

#[test]
fn attributes_come_before_the_text_around_them() {
    check("<p title=\"Text1\">Text2</p>", &["Text1", "Text2"]);
    check(
        "see <a href=\"http://yahoo.com\">yahoo</a>",
        &["see [[#$dp1]]yahoo[</a>]"],
    );
    check("Text1<option label=\"Text2\"/>.", &["Text1", "Text2", "."]);
    let input = "<input type=\"other\" value=\"Text\" placeholder=\"text-html5\"/>.";
    assert_eq!(shown(Config::html(), input)[..2], ["Text", "text-html5"]);
    let file = "<input type=\"file\" value=\"NotText\"/>.";
    assert_eq!(shown(Config::html(), file).len(), 1);
}

#[test]
fn void_elements_have_no_partner() {
    let units = units(Config::html(), "<br>text<br/>");
    assert!(units[0].source.codes.iter().all(|code| !code.paired));
    let ids: Vec<_> = units[0].source.codes.iter().map(|code| code.id).collect();
    assert_eq!(ids, [1, 2]);
}

#[test]
fn whitespace() {
    check(
        " <b>   text1\t\r\n\x0ctext2    </b> ",
        &["[<b>] text1 text2 [</b>]"],
    );
    check("<pre>\r\nX\r\nY\r\n</pre>", &["\nX\nY\n"]);
    check("</pre>", &[]);
}

#[test]
fn references() {
    check("&nbsp;M&#x0033;&#x20000;", &["\u{a0}M3\u{20000}"]);
    check("<pre><code>&lt;b></code></pre>", &["[<code>]<b>[</code>]"]);
    check("a&copy 1 &unknown; &#5;", &["a© 1 &unknown; [&#5;]"]);
}

#[test]
fn units_end_where_the_next_begins() {
    let input = "<td><p><h1>one</h1><h2>two</h2></p></td>";
    check(input, &["", "", "one", "two"]);
    check("<p>1.<br/>2.<p>Another", &["1.[<br/>]2.", "Another"]);
    check(
        "<p>Before:<ul><li>Item 1</li><li>Item 2</li></ul>after.</p>",
        &["Before:", "Item 1", "Item 2", "after."],
    );
}

#[test]
fn untranslatable_parts() {
    check(
        "<p translate='no'>no trans</p><p>Text <span translate='no'>no-trans</span></p>",
        &["Text [<span translate='no'>no-trans</span>]"],
    );
    check(
        "<p>a<span>b<span translate=\"no\">x<span translate=\"yes\">d</span>y</span>b</span>a</p>",
        &[
            "a[<span>]b[<span translate=\"no\">x][<span translate=\"yes\">]d[</span>][y</span>]b[</span>]a",
        ],
    );
    check("<p>a<script>if (a < b) c</script></p>", &["a"]);
}

#[test]
fn codes_found_by_a_rule() {
    let config = "useCodeFinder: true\n\
         codeFinderRules: \"#v1\\ncount.i=1\\nrule0=\\\\bVAR\\\\d\"\n\
         elements:\n  p: {ruleTypes: [TEXTUNIT]}\n  img: {ruleTypes: [INLINE], translatableAttributes: [alt]}\n\
         attributes:\n  title: {ruleTypes: [ATTRIBUTE_TRANS]}\n";
    assert_eq!(
        configured(
            config,
            "<p title='Title VAR1'>Para notVAR1 VAR2 <img alt='Alt VAR3'> after</p>"
        ),
        [
            "Title [VAR1]",
            "Alt [VAR3]",
            "Para notVAR1 [VAR2] [<img [#$tu3]>] after"
        ]
    );
}

#[test]
fn a_configuration_must_be_valid() {
    for yaml in [
        "elements: [",
        "elements:\n  '(':\n    ruleTypes: [INLINE]\n",
    ] {
        assert!(Config::from_yaml(yaml).is_err(), "{yaml}");
    }
}

#[test]
fn identifiers_name_the_units() {
    let units = units(Config::html(), "<p id=\"logo\">text</p>");
    assert_eq!(units[0].name.as_deref(), Some("logo-id"));
    assert_eq!(units[0].unit_type.as_deref(), Some("paragraph"));
}

#[test]
fn a_unit_inside_another_takes_its_name() {
    // Before that, a unit with a name of its own ends at the same depth.
    let input = "<p id=\"a\">x</p>\n<b>y<p id=\"b\">z<h1>w</h1></p></b>";
    let units = units(Config::xhtml(), input);
    let found: Vec<_> = units
        .iter()
        .map(|unit| (unit.source.text.as_ref(), unit.name.as_deref()))
        .collect();
    let expected = [
        ("x", Some("a-id")),
        ("w", Some("b-id")),
        ("z", Some("b-id")),
        ("y", None),
    ];
    assert_eq!(found, expected);
}

#[test]
fn overlapping_and_lonely_tags() {
    let pairs = |input: &str| -> Vec<(u32, bool)> {
        let units = units(Config::html(), input);
        let codes = units[0].source.codes.iter();
        codes.map(|code| (code.id, code.paired)).collect()
    };
    assert_eq!(
        pairs("<p><i><b>text</i></b></p>"),
        [(1, true), (2, true), (1, true), (2, true)]
    );
    assert_eq!(pairs("<p>some text</i></p>"), [(1, false)]);
    assert_eq!(pairs("<p><b>x<b>y</b>"), [(1, false), (2, true), (2, true)]);
}

#[test]
fn a_rule_can_match_a_part_of_an_inline_code() {
    let config = "useCodeFinder: true\ncodeFinderRules: \"#v1\\ncount.i=1\\nrule0=[^ ]\"\n\
         elements:\n  p: {ruleTypes: [TEXTUNIT]}\n  b: {ruleTypes: [INLINE]}\n  i: {ruleTypes: [INLINE]}\n";
    assert_eq!(
        configured(config, "<p>a<b>c<i>d e</p>"),
        ["[a][<b>][c][<i>][d] [e]"]
    );
}

#[test]
fn a_server_tag_in_a_tag_is_not_its_end() {
    check("<p><b x <% > %>>hello</b></p>", &["[<b x>]hello[</b>]"]);
}

#[test]
fn hostile_input_does_not_take_long() {
    let start = std::time::Instant::now();
    for part in [
        "<b>",
        "<b><i></b>",
        "<!DOCTYPE [",
        "<!-- ",
        "<a b=\"",
        "<p><b>x",
    ] {
        shown(Config::html(), &part.repeat(50_000));
    }
    let attributes: String = (0..50_000).map(|i| format!(" a{i}=1")).collect();
    shown(Config::html(), &format!("<p><b{attributes}>x</b></p>"));
    let gaps = "<b>1</b><!ENTITY x \"y\">".repeat(50_000);
    shown(Config::html(), &format!("<p>{gaps}z</p>"));
    shown(Config::xhtml(), &"<p>a".repeat(50_000));
    // Quadratic time would be minutes.
    assert!(start.elapsed().as_secs() < 20);
}
