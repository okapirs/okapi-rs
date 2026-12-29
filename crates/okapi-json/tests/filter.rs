//! Okapi's own `JSONFilterTest` and the places where the port differs on purpose. The
//! subfilter cases are in okapi-cli, which has both filters.

use std::sync::Arc;

use okapi_core::{Event, Filter, FilterError, Params, TextUnit};
use okapi_json::{Config, JsonFilter};

fn units(config: Config, input: &str) -> Vec<TextUnit<'_>> {
    let mut units = Vec::new();
    let mut sink = |event| {
        if let Event::TextUnit(unit) = event {
            units.push(unit);
        }
    };
    JsonFilter::new(config)
        .unwrap()
        .extract(input, &mut sink)
        .unwrap();
    units
}

fn texts(config: Config, input: &str) -> Vec<String> {
    units(config, input)
        .iter()
        .map(|unit| unit.source.text.to_string())
        .collect()
}

/// Pairs of name and text.
fn named(config: Config, input: &str) -> Vec<(String, String)> {
    let named = |unit: &TextUnit<'_>| {
        (
            unit.name.as_deref().unwrap_or_default().to_owned(),
            unit.source.text.to_string(),
        )
    };
    units(config, input).iter().map(named).collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|&(name, text)| (name.to_owned(), text.to_owned()))
        .collect()
}

fn error(input: &str) -> FilterError {
    JsonFilter::new(Config::default())
        .unwrap()
        .extract(input, &mut |_| {})
        .unwrap_err()
}

fn full_path() -> Config {
    Config {
        use_full_key_path: true,
        ..Config::default()
    }
}

#[test]
fn values_with_a_key_are_extracted_by_default() {
    let input = r#"{"key" : { "key2" : "Text1" }, "list": [["x"], "y"], "n": 1, "b": true }"#;
    assert_eq!(named(Config::default(), input), pairs(&[("key2", "Text1")]));
}

#[test]
fn list_items_are_extracted_on_request() {
    let config = Config {
        extract_standalone: true,
        ..Config::default()
    };
    let input = r#"{ "key" : [ "Text1", "Text2" ] }"#;
    assert_eq!(
        named(config, input),
        pairs(&[("key", "Text1"), ("key", "Text2")])
    );
}

#[test]
fn exceptions_reverse_the_default() {
    let input = r#"{ "key1" : "Text1", "other": "Text2" }"#;
    let config = |extract_all_pairs| Config {
        extract_all_pairs,
        exceptions: "key?".to_owned(),
        ..Config::default()
    };
    assert_eq!(texts(config(true), input), ["Text2"]);
    assert_eq!(texts(config(false), input), ["Text1"]);
}

#[test]
fn extraction_rules_decide_alone() {
    let config = Config {
        extraction_rules: "foo".to_owned(),
        ..Config::default()
    };
    let input = r#"{ "name": "value", "foo": "extract me", "foobar": "no" }"#;
    assert_eq!(named(config, input), pairs(&[("foo", "extract me")]));
}

#[test]
fn full_paths_with_and_without_the_leading_slash() {
    let input = r#"{"key" : [{ "key1" : "a"}, {"key2" : "b"}], "key3": "c" }"#;
    let expected = pairs(&[("/key/key1", "a"), ("/key/key2", "b"), ("/key3", "c")]);
    assert_eq!(named(full_path(), input), expected);
    let config = Config {
        leading_slash: false,
        ..full_path()
    };
    let expected = pairs(&[("key/key1", "a"), ("key/key2", "b"), ("key3", "c")]);
    assert_eq!(named(config, input), expected);
}

#[test]
fn full_paths_number_list_items() {
    let config = Config {
        extract_standalone: true,
        ..full_path()
    };
    let input = r#"{ foo: ["a", ["b", ["c"]], "d"] }"#;
    let expected = pairs(&[
        ("/foo/array:0", "a"),
        ("/foo/array:1/array:0", "b"),
        ("/foo/array:1/array:1/array:0", "c"),
        ("/foo/array:2", "d"),
    ]);
    assert_eq!(named(config.clone(), input), expected);
    // Objects are not counted, as in Okapi.
    let input = r#"{ foo: ["a", { foo2: ["b", "c"]}, "d"] }"#;
    assert_eq!(named(config, input)[2].0, "/foo/foo2/array:1/array:1");
}

#[test]
fn escapes_are_decoded() {
    let input = r#"{"k": "a\/b\\ \"q\" \n\t\u017c\ud83d\ude00"}"#;
    assert_eq!(texts(Config::default(), input), ["a/b\\ \"q\" \n\tż😀"]);
}

#[test]
fn the_code_finder_protects_matches_in_document_format() {
    let rules = vec!["</?([A-Z0-9a-z]*)\\b[^>]*>".to_owned(), "\n".to_owned()];
    let config = Config {
        code_finder_rules: Some(rules),
        escape_forward_slashes: false,
        ..Config::default()
    };
    let units = units(
        config,
        r#"{ "foo": "<a href=\"http://x\">two \n lines</a>" }"#,
    );
    assert_eq!(units[0].source.text, "two  lines");
    let codes: Vec<_> = units[0]
        .source
        .codes
        .iter()
        .map(|code| code.data.as_ref())
        .collect();
    assert_eq!(codes, [r#"<a href=\"http://x\">"#, r"\n", "</a>"]);
}

#[test]
fn notes_describe_the_units_of_their_object() {
    let config = Config {
        note_rules: "date|description".to_owned(),
        ..Config::default()
    };
    let units = units(config, r#"{ "foo": "Extract me", "description": "blah" }"#);
    assert_eq!(units.len(), 1);
    let note = &units[0].meta.as_ref().unwrap().notes[0];
    assert_eq!(
        (note.from.as_deref(), note.text.as_str()),
        (Some("description"), "blah")
    );
}

#[test]
fn identifiers_replace_names() {
    let config = Config {
        id_rules: "id".to_owned(),
        ..Config::default()
    };
    let input = r#"[{ "id": "123", "foo": "a" }, { "foo": "b" }]"#;
    assert_eq!(
        named(config.clone(), input),
        pairs(&[("123", "a"), ("foo", "b")])
    );
    let config = Config {
        use_id_stack: true,
        ..config
    };
    let input = r#"{ "id": "1", "content": { "id": "2", "foo": "a" } }"#;
    assert_eq!(named(config, input), pairs(&[("1/2", "a")]));
}

#[test]
fn metadata_reaches_nested_units_but_not_the_next_object() {
    let config = Config {
        meta_rules: r".*?/shots/shot-\d+".to_owned(),
        ..full_path()
    };
    let input = r#"{
        "rec1": { "text": { "one": "a", "other": "b" }, "shots": { "shot-1": "url" } },
        "rec2": { "text": "c", "shots": {} }
    }"#;
    let units = units(config, input);
    let context = [("/rec1/shots/shot-1".to_owned(), "url".to_owned())];
    assert_eq!(units[0].meta.as_ref().unwrap().context, context);
    assert_eq!(units[1].meta.as_ref().unwrap().context, context);
    assert_eq!(units[2].meta, None);
}

#[test]
fn metadata_names_carry_the_identifiers_and_repeats_replace() {
    let config = Config {
        id_rules: "id".to_owned(),
        meta_rules: "foo".to_owned(),
        use_id_stack: true,
        ..Config::default()
    };
    let units = units(
        config,
        r#"{ "id": "7", "name": "a", "foo": "old", "foo": "new" }"#,
    );
    let meta = units[0].meta.as_ref().unwrap();
    assert_eq!(meta.context, [("7/foo".to_owned(), "new".to_owned())]);
}

#[test]
fn widths_come_from_a_configuration_file() {
    let params = Params::parse(
        "#v1\nextractAllPairs.b=false\nexceptions=title|content\nmaxwidthRules=max\nmaxwidthSizeUnit=char",
    );
    let config = Config::from_params(&params).unwrap();
    let input = r#"[{ "title": "a", "x": { "content": "b", "max": 600 }, "no": "c" }]"#;
    let units = units(config, input);
    assert_eq!(units.len(), 2);
    assert_eq!(units[0].meta, None);
    let meta = units[1].meta.as_ref().unwrap();
    assert_eq!(
        (meta.max_width.as_deref(), meta.size_unit.as_deref()),
        (Some("600"), Some("char"))
    );
}

#[test]
fn a_missing_subfilter_is_an_error() {
    let config = Config::from_params(&Params::parse("subfilter=okf_html")).unwrap();
    assert!(config.uses_subfilter());
    let error = JsonFilter::new(config.clone()).unwrap_err();
    assert!(matches!(error, FilterError::Unsupported(_)));

    // This filter cannot read a part of a document.
    let json = Arc::new(JsonFilter::new(Config::default()).unwrap());
    let filter = JsonFilter::with_subfilter(config, json).unwrap();
    let error = filter.extract("{\"a\": \"{}\"}", &mut |_| {}).unwrap_err();
    assert!(matches!(error, FilterError::Unsupported(_)));
}

#[test]
fn comments_words_and_single_quotes_are_accepted() {
    let input =
        "// a\n{ /* b /* c */ */ foo: 'x', $id: bar, 12: \"y\" # d\n, true: 'z' <!-- e --> }";
    let expected = pairs(&[("foo", "x"), ("12", "y"), ("true", "z")]);
    assert_eq!(named(Config::default(), input), expected);
}

#[test]
fn malformed_documents_are_errors() {
    for input in [
        "",
        "{",
        "[1,]",
        "{,}",
        "{\"a\"}",
        "{\"a\": }",
        "{\"a\": 1 \"b\": 2}",
        "{} {}",
        "[1}",
        "]",
        "{\"a\": \"x}",
        "{\"a\": \"\\x\"}",
        "{\"a\": \"\\u12\"}",
        "{\"a\": \"x\ny\"}",
        "/* x",
        "<!-- x",
        "12a",
        "{\"a\": \"\\",
    ] {
        error(input);
    }
}

#[test]
fn errors_tell_the_place() {
    let FilterError::Syntax { line, column, .. } = error("{\n  \"ż\": ?\n}") else {
        panic!()
    };
    assert_eq!((line, column), (2, 8));
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let depth = 200_000;
    let input = format!("{}\"x\"{}", "[".repeat(depth), "]".repeat(depth));
    let config = Config {
        extract_standalone: true,
        ..Config::default()
    };
    assert_eq!(texts(config, &input), ["x"]);
}

// Deliberate differences from Okapi.

#[test]
fn escaped_quotes_do_not_end_or_change_a_string() {
    assert_eq!(
        texts(Config::default(), r#"{"a": "q\u0022z", b: 'it\'s'}"#),
        ["q\"z", "it's"]
    );
}

#[test]
fn what_xml_cannot_carry_becomes_a_code() {
    let units = units(Config::default(), r#"{"a": "x\b\u0001\ud83dy"}"#);
    assert_eq!(units[0].source.text, "xy");
    let codes: Vec<_> = units[0]
        .source
        .codes
        .iter()
        .map(|code| code.data.as_ref())
        .collect();
    assert_eq!(codes, [r"\b", r"\u0001", r"\ud83d"]);
}

#[test]
fn several_identifiers_in_one_object_do_not_leak() {
    let config = Config {
        id_rules: "id|sku".to_owned(),
        use_id_stack: true,
        ..Config::default()
    };
    let input = r#"[{ "id": "1", "sku": "2", "t": "a" }, { "id": "3", "t": "b" }]"#;
    assert_eq!(named(config, input), pairs(&[("1/2", "a"), ("3", "b")]));
}

#[test]
fn an_empty_path_is_not_a_crash() {
    let config = Config {
        leading_slash: false,
        ..full_path()
    };
    assert_eq!(named(config, r#"{"": "x"}"#), pairs(&[("", "x")]));
}

#[test]
fn rules_take_linear_time() {
    const N: usize = 50_000;
    let config = Config {
        id_rules: "id".to_owned(),
        meta_rules: "m.*".to_owned(),
        use_id_stack: true,
        ..Config::default()
    };
    let nested = r#"{"id":"1","a":"#.repeat(N) + r#"{"t":"x"}"# + &"}".repeat(N);
    assert_eq!(units(config.clone(), &nested).len(), 1);
    let members: String = (0..N).map(|i| format!(r#""m{i}":"v","#)).collect();
    // Quadratic time would be minutes.
    assert_eq!(units(config, &format!(r#"{{{members}"t":"x"}}"#)).len(), 1);
}
