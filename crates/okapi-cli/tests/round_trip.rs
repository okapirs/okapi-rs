//! JSON to XLIFF and back, checked against files written by Tikal.

use std::collections::HashMap;

use okapi_core::{
    Encoding, IssueKind, MergeReport, Params, TextFragment, TranslatedUnit, Translations, encode,
    merge,
};
use okapi_json::{Config, JsonFilter};
use okapi_xliff::{Options, extract, read};

fn filter(config: &str) -> JsonFilter {
    JsonFilter::new(Config::from_params(&Params::parse(config)).unwrap()).unwrap()
}

fn options<'o>(original: &'o str, config_id: Option<&'o str>) -> Options<'o> {
    Options {
        original,
        source_language: "en",
        target_language: Some("pl"),
        mime_type: "application/json",
        encoding: "UTF-8",
        config_id,
    }
}

/// Extracts `input`, edits the XLIFF and merges it back.
fn translate(config: &str, input: &str, edit: impl Fn(String) -> String) -> (String, MergeReport) {
    let filter = filter(config);
    let xliff = edit(extract(&filter, input, options("x.json", None)).unwrap());
    merge(&filter, input, &read(&xliff).unwrap()).unwrap()
}

fn replace(from: &str, to: &str) -> impl Fn(String) -> String {
    let element = |text: &str| format!("<target xml:lang=\"pl\">{text}</target>");
    let (from, to) = (element(from), element(to));
    move |xliff| {
        assert!(xliff.contains(&from), "{from} is not in {xliff}");
        xliff.replace(&from, &to)
    }
}

fn kinds(report: MergeReport) -> Vec<IssueKind> {
    report.issues.into_iter().map(|issue| issue.kind).collect()
}

const CODES: &str =
    "useCodeFinder.b=true\ncodeFinderRules.count.i=1\ncodeFinderRules.rule0=<[^>]+>";

#[test]
fn the_xliff_is_the_one_tikal_writes() {
    let input = include_str!("golden/default.json");
    let expected = include_str!("golden/default.json.xlf");
    assert_eq!(
        extract(&filter(""), input, options("default.json", None)).unwrap(),
        expected
    );

    let input = include_str!("golden/rules.json");
    let expected = include_str!("golden/rules.json.xlf");
    let config = include_str!("golden/okf_json@rules.fprm");
    let options = options("rules.json", Some("okf_json@rules.fprm"));
    assert_eq!(extract(&filter(config), input, options).unwrap(), expected);
}

#[test]
fn an_unchanged_translation_gives_back_the_same_bytes() {
    for config in ["", CODES, "extractIsolatedStrings.b=true"] {
        for input in [
            include_str!("golden/default.json"),
            include_str!("golden/rules.json"),
            r#"{ "a" : "x\b/\/\u00e9\ud83d" , /* c */ 'b':'it\'s "ok"'}"#,
        ] {
            let (output, report) = translate(config, input, |xliff| xliff);
            assert_eq!(output, input);
            assert_eq!(report.issues, []);
            assert_eq!(report.untranslated, 0);
        }
    }
}

#[test]
fn only_translated_text_changes() {
    let input = "{ \"a\" : \"one\" , // c\n  \"b\": \"two / \\u00e9\" }";
    let (output, report) = translate("", input, replace("one", "jeden / \"1\"\n\\"));
    assert_eq!(
        output,
        "{ \"a\" : \"jeden \\/ \\\"1\\\"\\n\\\\\" , // c\n  \"b\": \"two / \\u00e9\" }"
    );
    assert_eq!(
        (report.units, report.untranslated, report.issues),
        (2, 0, vec![])
    );
}

#[test]
fn slashes_and_single_quotes_follow_the_configuration_and_the_document() {
    let edit = replace("one", "it's \"/\"");
    let (output, _) = translate("escapeForwardSlashes.b=false", "{a: 'one'}", edit);
    assert_eq!(output, r#"{a: 'it\'s "/"'}"#);
}

#[test]
fn codes_can_move_and_keep_their_original_content() {
    let input = r#"{"a": "<b>one<\/b> two"}"#;
    let from = r#"<ph id="1">&lt;b></ph>one<ph id="2">&lt;\/b></ph> two"#;
    let to = r#"dwa <ph id="1">[1]</ph>jeden<x id="2"/>"#;
    let (output, report) = translate(CODES, input, replace(from, to));
    assert_eq!(output, r#"{"a": "dwa <b>jeden<\/b>"}"#);
    assert_eq!(report.issues, []);
}

#[test]
fn damaged_codes_are_reported() {
    let from = r#"<ph id="1">&lt;b></ph>one<ph id="2">&lt;\/b></ph>"#;
    let to = r#"<ph id="1">&lt;b></ph>jeden<x id="1"/><ph id="9">!</ph>"#;
    let (output, report) = translate(CODES, r#"{"a": "<b>one<\/b>"}"#, replace(from, to));
    assert_eq!(output, r#"{"a": "<b>jeden<b>!"}"#);
    let expected = [
        IssueKind::RepeatedCode("1".to_owned()),
        IssueKind::UnknownCode("9".to_owned()),
        IssueKind::MissingCode("2".to_owned()),
    ];
    assert_eq!(kinds(report), expected);
}

#[test]
fn a_missing_target_keeps_the_source_and_an_empty_one_does_not() {
    let input = r#"{"a": "one", "b": "two"}"#;
    let (output, report) = translate("", input, |xliff| {
        let xliff = xliff.replace("<target xml:lang=\"pl\">one</target>", "");
        replace("two", "")(xliff)
    });
    assert_eq!(output, r#"{"a": "one", "b": ""}"#);
    assert_eq!(report.untranslated, 1);
    assert_eq!(kinds(report), [IssueKind::EmptyTarget]);
}

#[test]
fn a_translation_of_another_text_is_reported() {
    let filter = filter("");
    let unit = TranslatedUnit {
        source: TextFragment::plain("one"),
        target: Some(TextFragment::plain("jeden")),
    };
    let translations = Translations {
        units: HashMap::from([("tu1".to_owned(), unit)]),
        ..Translations::default()
    };
    let (output, report) = merge(&filter, r#"{"a": "changed"}"#, &translations).unwrap();
    assert_eq!(output, r#"{"a": "jeden"}"#);
    assert_eq!(kinds(report), [IssueKind::SourceChanged]);
}

#[test]
fn codes_in_single_quoted_strings_are_escaped_for_them() {
    let from = r#"hello <ph id="1">&lt;a b='x' c=\"y\"></ph>"#;
    let to = from.replace("hello", "cześć");
    let input = r#"{a: 'hello <a b=\'x\' c="y">'}"#;
    let (output, report) = translate(CODES, input, replace(from, &to));
    assert_eq!(output, r#"{a: 'cześć <a b=\'x\' c="y">'}"#);
    assert_eq!(report.issues, []);
}

#[test]
fn noncharacters_survive() {
    let input = "{\"a\": \"hi\u{fffe}x\u{ffff}\"}";
    let (output, report) = translate("", input, |xliff| xliff);
    assert_eq!((output.as_str(), report.issues), (input, vec![]));
    let from = r#"hi<ph id="1">\ufffe</ph>x<ph id="2">\uffff</ph>"#;
    let (output, _) = translate("", input, replace(from, &from.replace("hi", "o")));
    assert_eq!(output, r#"{"a": "o\ufffex\uffff"}"#);
}

#[test]
fn characters_missing_from_the_encoding_are_escaped() {
    let latin = Encoding::for_label("iso-8859-1").unwrap();
    let text = "{\"a\": \"zażó😀\"}".to_owned();
    assert_eq!(
        encode(&filter(""), text, latin),
        b"{\"a\": \"za\\u017c\xF3\\ud83d\\ude00\"}"
    );
}

#[test]
fn yen_signs_are_not_backslashes() {
    let encoding = Encoding::for_label("shift_jis").unwrap();
    let text = "{\"a\": \"¥100\"}".to_owned();
    assert_eq!(
        encode(&filter(""), text, encoding),
        br#"{"a": "\u00a5100"}"#
    );
}

#[test]
fn unknown_codes_cannot_break_the_json() {
    let from = r#"x <ph id="1">&lt;b></ph>"#;
    let input = r#"{"a": "x <b>"}"#;
    for (data, expected) in [
        (r#"z"z\"#, r#"z\"z\\"#),
        (r#"\"<i>\n"#, r#"\"<i>\n"#),
        (r"\x", r"\\x"),
        (r"\u12g4", r"\\u12g4"),
    ] {
        let to = format!(r#"{from}<ph id="7">{}</ph>"#, data.replace('<', "&lt;"));
        let (output, report) = translate(CODES, input, replace(from, &to));
        assert_eq!(output, format!(r#"{{"a": "x <b>{expected}"}}"#));
        assert_eq!(report.issues.len(), 1);
    }
}
