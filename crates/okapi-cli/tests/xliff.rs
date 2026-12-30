//! XLIFF as a document to translate, checked against files written by Tikal.

use okapi_core::{FilterError, IssueKind, Params};
use okapi_xliff::{Options, TranslatedXliff, XliffConfig, XliffFilter};

const SHOP: &str = include_str!("golden/shop.xliff");
const STUDIO: &str = include_str!("golden/studio.sdlxliff");

fn extract(filter: &XliffFilter, input: &str) -> String {
    let options = Options {
        original: "",
        source_language: "en-US",
        target_language: Some("pl-PL"),
        mime_type: XliffFilter::MIME_TYPE,
        encoding: "utf-8",
        config_id: None,
    };
    filter.extract(input, options).unwrap()
}

/// Merges `input` with what `change` makes of its XLIFF.
fn change(
    filter: &XliffFilter,
    input: &str,
    change: impl FnOnce(String) -> String,
) -> (String, Vec<IssueKind>) {
    let xliff = change(extract(filter, input));
    let translated = TranslatedXliff::read(&xliff).unwrap();
    let (output, report) = filter.merge(input, &translated).unwrap();
    let issues = report.issues.into_iter().map(|issue| issue.kind);
    (output, issues.collect())
}

/// An XLIFF document with some units in it.
fn document(units: &str) -> String {
    format!(
        "<xliff version=\"1.2\" xmlns=\"urn:oasis:names:tc:xliff:document:1.2\"><file original=\"a\" \
         source-language=\"en-US\" target-language=\"pl-PL\" datatype=\"plaintext\"><body>{units}\
         </body></file></xliff>"
    )
}

/// Merges a unit whose source is also its target with another text there.
#[track_caller]
fn check(source: &str, translation: (&str, &str), expected: &str, issues: &[IssueKind]) {
    let input = document(&format!(
        "<trans-unit id=\"1\"><source>{source}</source><target>{source}</target></trans-unit>"
    ));
    let (output, found) = change(&XliffFilter::default(), &input, |xliff| {
        let (before, target) = xliff.split_at(xliff.find("<target").unwrap());
        let (from, to) = translation;
        assert!(target.contains(from), "{from} is not in {target}");
        format!("{before}{}", target.replacen(from, to, 1))
    });
    let start = output.find("<target>").unwrap() + "<target>".len();
    let end = output.find("</target>").unwrap();
    assert_eq!(&output[start..end], expected);
    assert_eq!(found, issues);
    // Nothing else is different.
    let start = input.find("<target>").unwrap() + "<target>".len();
    let rest = &input[start + source.len()..];
    assert_eq!(output, format!("{}{expected}{rest}", &input[..start]));
}

#[test]
fn the_xliff_is_the_one_tikal_writes() {
    let xliff = extract(&XliffFilter::default(), SHOP);
    assert_eq!(xliff, include_str!("golden/shop.xliff.xlf"));
    let xliff = extract(&XliffFilter::new(XliffConfig::sdl()), STUDIO);
    assert_eq!(xliff, include_str!("golden/studio.sdlxliff.xlf"));
}

/// Only units that had no text in their targets get one.
#[test]
fn only_missing_targets_are_added() {
    let (output, issues) = change(&XliffFilter::default(), SHOP, |xliff| xliff);
    assert_eq!(issues, []);
    let count = "only <ph id=\"3\">{1}</ph></g>.</source>\n";
    let chips = "rid=\"7\"/></source>\n";
    let expected = SHOP
        .replace(
            count,
            &format!(
                "{count}        <target xml:lang=\"pl-PL\">There are <x id=\"1\" \
                 equiv-text=\"{{0}}\"/> items for <g id=\"2\" ctype=\"bold\">only \
                 <ph id=\"3\">{{1}}</ph></g>.</target>\n"
            ),
        )
        .replace("<target/>", "<target>  Pay &lt;now>  </target>")
        .replace(
            chips,
            &format!(
                "{chips}        <target xml:lang=\"pl-PL\">Fish &amp; chips <bx id=\"1\" \
                 rid=\"7\"/>today<ex id=\"2\" rid=\"7\"/></target>\n"
            ),
        );
    assert_eq!(output, expected);
}

#[test]
fn translated_text_goes_into_the_target() {
    let (output, issues) = change(&XliffFilter::default(), SHOP, |xliff| {
        let xliff = xliff.replace("  Pay &lt;now>  </target>", "  Zapłać &amp; idź  </target>");
        // The codes swap their places, and only one of the segments changes.
        let xliff = xliff.replace(
            "<target xml:lang=\"pl-PL\">There are <ph id=\"1\"></ph> items for ",
            "<target xml:lang=\"pl-PL\">Jest ",
        );
        let xliff = xliff.replace(
            "{1}</ph><ept id=\"2\"></ept>.</target>",
            "{1}</ph><ept id=\"2\"></ept> z <ph id=\"1\"></ph>.</target>",
        );
        let segment = "<mrk mid=\"1\" mtype=\"seg\">Second <bpt id=\"1\"></bpt>one<ept id=\"1\">\
                       </ept>.</mrk> <mrk mid=\"2\" mtype=\"seg\">Third one.</mrk></target>";
        assert!(xliff.contains(segment));
        let new = segment
            .replace("Second", "Drugie")
            .replace(">one<", ">jedno<");
        xliff.replace(segment, &new)
    });
    assert_eq!(issues, []);
    for expected in [
        "<target>  Zapłać &amp; idź  </target>",
        "Jest <g id=\"2\" ctype=\"bold\">only <ph id=\"3\">{1}</ph></g> z \
         <x id=\"1\" equiv-text=\"{0}\"/>.</target>",
        "<target><mrk mid=\"0\" mtype=\"seg\">Pierwsze.</mrk> <mrk mid=\"1\" mtype=\"seg\">Drugie \
         <g id=\"1\">jedno</g>.</mrk> <mrk mid=\"2\" mtype=\"seg\">Third one.</mrk></target>",
        "<source><![CDATA[Fish & chips]]> <bx id=\"1\" rid=\"7\"/>today<ex id=\"2\" rid=\"7\"/>",
    ] {
        assert!(output.contains(expected), "{expected} is not in {output}");
    }
}

/// Trados Studio only looks at the state of a segment.
#[test]
fn segments_of_studio_get_a_state() {
    let filter = XliffFilter::new(XliffConfig::sdl());
    let (output, issues) = change(&filter, STUDIO, |xliff| {
        let (before, target) = xliff.split_at(xliff.find("<target").unwrap());
        let target = target.replacen("This is ", "To jest ", 1);
        let target = target.replace("Kind regards</mrk></target>", "Pozdrawiam</mrk></target>");
        format!("{before}{target}")
    });
    assert_eq!(issues, []);
    let expected = STUDIO
        .replace(
            "czytelniku.</mrk> <mrk mtype=\"seg\" mid=\"2\">This is",
            "czytelniku.</mrk> <mrk mtype=\"seg\" mid=\"2\">To jest",
        )
        .replace(
            "<mrk mtype=\"seg\" mid=\"3\"/>",
            "<mrk mtype=\"seg\" mid=\"3\">Pozdrawiam</mrk>",
        )
        .replace("conf=\"Draft\"", "conf=\"Translated\"")
        .replace(
            "<sdl:seg id=\"3\"/>",
            "<sdl:seg id=\"3\" conf=\"Translated\"/>",
        );
    assert_eq!(output, expected);
}

#[test]
fn codes_do_not_break_the_document() {
    let source = "a <g id=\"1\">b</g> <g id=\"2\">c</g> <x id=\"3\"/>";
    let open = |id: u8| format!("<bpt id=\"{id}\"></bpt>");
    let close = |id: u8| format!("<ept id=\"{id}\"></ept>");
    let whole = format!(
        "a {}b{} {}c{} <ph id=\"3\"></ph>",
        open(1),
        close(1),
        open(2),
        close(2)
    );
    // One inside the other.
    let nested = format!(
        "{}{}x{}{} <ph id=\"3\"></ph>",
        open(2),
        open(1),
        close(1),
        close(2)
    );
    let expected = "<g id=\"2\"><g id=\"1\">x</g></g> <x id=\"3\"/>";
    check(source, (&whole, &nested), expected, &[]);
    // Across each other.
    let crossed = format!(
        "{}x{}y{}z{} <ph id=\"3\"></ph>",
        open(1),
        open(2),
        close(1),
        close(2)
    );
    let expected = "xyz <g id=\"1\"></g><g id=\"2\"></g><x id=\"3\"/>";
    check(
        source,
        (&whole, &crossed),
        expected,
        &[IssueKind::MisplacedCodes],
    );
    // Lost and invented ones.
    let missing = IssueKind::MissingCode("3".to_owned());
    check(
        source,
        (" <ph id=\"3\"></ph>", ""),
        "a <g id=\"1\">b</g> <g id=\"2\">c</g>",
        &[missing],
    );
    let unknown = IssueKind::UnknownCode("9".to_owned());
    let new = "a &amp; &lt;/target&gt; ]]&gt;<ph id=\"9\">&lt;/target></ph>";
    let expected = "a &amp; &lt;/target> ]]&gt;<g id=\"1\">b</g> <g id=\"2\">c</g> <x id=\"3\"/>";
    check(source, ("a ", new), expected, &[unknown]);
}

/// Terms and the like are the same elements in the new XLIFF. They have no numbers there.
#[test]
fn marked_text_stays_marked() {
    let source = "a <mrk mtype=\"term\" comment=\"c\">b</mrk> <mrk mtype=\"x-own\">c</mrk>";
    let term = "<mrk comment=\"c\" mtype=\"term\">";
    let own = "<mrk mtype=\"x-own\">";
    let whole = format!("a {term}b</mrk> {own}c</mrk>");
    // They swap their places.
    let new = format!("{own}x</mrk> i {term}y</mrk>");
    let expected = "<mrk mtype=\"x-own\">x</mrk> i <mrk mtype=\"term\" comment=\"c\">y</mrk>";
    check(source, (&whole, &new), expected, &[]);
    // One inside the other.
    let new = format!("{own}x{term}y</mrk>z</mrk>");
    let expected = "<mrk mtype=\"x-own\">x<mrk mtype=\"term\" comment=\"c\">y</mrk>z</mrk>";
    check(source, (&whole, &new), expected, &[]);
}

/// The translation does not show everything in a segment.
#[test]
fn unchanged_segments_stay_as_they_are() {
    let one = "<mrk mtype=\"seg\"  mid=\"1\"><mrk mtype=\"x-sdl-comment\" cid=\"c\">a</mrk>\n \
               <!-- c --><x id=\"1\" /></mrk>";
    let source = format!("{one} <mrk mtype=\"seg\" mid=\"2\">b</mrk>");
    let two = "<mrk mid=\"2\" mtype=\"seg\">b</mrk>";
    check(
        &source,
        (two, "<mrk mid=\"2\" mtype=\"seg\">c</mrk>"),
        &format!("{one} <mrk mtype=\"seg\" mid=\"2\">c</mrk>"),
        &[],
    );
    // The second one is a part of the first now.
    check(
        &source,
        (&format!("</mrk> {two}"), " b</mrk>"),
        "<mrk mtype=\"seg\"  mid=\"1\">a <x id=\"1\" /> b</mrk>",
        &[IssueKind::SegmentsChanged],
    );
}

/// The same code can be in several segments, each time with something else about it.
#[test]
fn segments_keep_their_codes() {
    let segment = |mid, text: &str| format!("<mrk mtype=\"seg\" mid=\"{mid}\">{text}</mrk>");
    let shown = |mid, text: &str| format!("<mrk mid=\"{mid}\" mtype=\"seg\">{text}</mrk>");
    let code = |text, xid| format!("{text}<x id=\"1\" xid=\"{xid}\"/>");
    let shown_code = |text| format!("{text}<ph id=\"1\"></ph>");
    let (a, b, c, d) = ("a", "b", "c", "d");
    let source = format!("{} {}", segment(1, &code(a, 7)), segment(2, &code(b, 8)));
    let all = format!("{} {}", shown(1, &shown_code(a)), shown(2, &shown_code(b)));
    let check = |translation: String, expected: String| {
        check(
            &source,
            (&all, &translation),
            &expected,
            &[IssueKind::SegmentsChanged],
        );
    };
    // Moved ones, whether they are changed or not.
    for (one, two) in [(a, b), (a, c), (c, b), (c, d)] {
        check(
            format!(
                "{} {}",
                shown(2, &shown_code(two)),
                shown(1, &shown_code(one))
            ),
            format!(
                "{} {}",
                segment(2, &code(two, 8)),
                segment(1, &code(one, 7))
            ),
        );
    }
    // Joined ones.
    let joined = format!("{} {}", shown_code(a), shown_code(b));
    let expected = format!("{} {}", code(a, 7), code(b, 8));
    check(shown(1, &joined), segment(1, &expected));
    check(shown(2, &joined), segment(2, &expected));
    check(joined, expected);
}

/// Those in others are not allowed, but nothing may be there twice.
#[test]
fn segments_in_segments_are_not_repeated() {
    let (output, _) = change(
        &XliffFilter::default(),
        &document(
            "<trans-unit id=\"1\"><source>s</source><target><mrk mtype=\"seg\" mid=\"1\">a<mrk \
             mtype=\"seg\" mid=\"2\">b</mrk>c</mrk> <mrk mtype=\"seg\" mid=\"3\">d</mrk></target>\
             </trans-unit>",
        ),
        |xliff| xliff.replace(">d</mrk>", ">e</mrk>"),
    );
    let (_, target) = output.split_once("<target").unwrap();
    let texts = target.split('<').filter_map(|part| part.split_once('>'));
    let text: String = texts.map(|(_, text)| text).collect();
    assert_eq!(text.replace(' ', ""), "abce", "{output}");
}

/// A target can lack segments until somebody translates them.
#[test]
fn missing_segments_can_be_added() {
    let segment = |mid, text: &str| format!("<mrk mtype=\"seg\" mid=\"{mid}\">{text}</mrk>");
    let shown = |mid, text: &str| format!("<mrk mid=\"{mid}\" mtype=\"seg\">{text}</mrk>");
    let (a, b) = ("a<x id=\"1\" xid=\"7\"/>", "b<x id=\"1\" xid=\"8\"/>");
    let (shown_a, shown_b) = ("a<ph id=\"1\"></ph>", "b<ph id=\"1\"></ph>");
    let (one, two, three) = (segment(1, a), segment(2, b), segment(3, "c"));
    let new = format!("{} {}", shown(1, shown_a), shown(2, shown_b));
    let cases = [
        (two.clone(), shown(2, shown_b), vec![]),
        (one.clone(), shown(1, shown_a), vec![]),
        // Nothing may go or move without a word.
        (
            format!("{one} {two} {three}"),
            format!("{new} {}", shown(3, "c")),
            vec![IssueKind::SegmentsChanged],
        ),
        (
            format!("{two} {one}"),
            format!("{} {}", shown(2, shown_b), shown(1, shown_a)),
            vec![IssueKind::SegmentsChanged],
        ),
    ];
    for (target, shown, expected) in cases {
        let input = document(&format!(
            "<trans-unit id=\"1\"><source>{a} {b}</source><seg-source>{one} {two}</seg-source>\
             <target>{target}</target></trans-unit>"
        ));
        let (output, issues) = change(&XliffFilter::default(), &input, |xliff| {
            let (before, target) = xliff.split_at(xliff.find("<target").unwrap());
            assert!(target.contains(&shown), "{shown} is not in {target}");
            format!("{before}{}", target.replacen(&shown, &new, 1))
        });
        assert_eq!(issues, expected, "{target}");
        let new = format!("<target>{one} {two}</target>");
        assert!(output.contains(&new), "{output}");
    }
}

#[test]
fn only_targets_of_units_are_written() {
    let input = document(
        "<trans-unit id=\"1\"><source>a</source><m:meta xmlns:m=\"m\"><m:target>b</m:target></m:meta>\
         <target>c</target></trans-unit><trans-unit id=\"2\"><source/></trans-unit>\
         <trans-unit id=\"3\"><source></source><target> </target></trans-unit>",
    );
    let (output, issues) = change(&XliffFilter::default(), &input, |xliff| {
        assert!(xliff.contains(">c</target>"), "{xliff}");
        xliff.replace(">c</target>", ">d</target>")
    });
    assert_eq!(issues, []);
    assert_eq!(output, input.replace(">c<", ">d<"));
}

/// The text of a `<sub>` is a part of the text around it.
#[test]
fn texts_in_codes_are_translated() {
    let source = "x <ph id=\"1\">&lt;img alt=\"<sub>see</sub>\"/></ph>";
    let expected = source.replace("see", "patrz");
    check(source, ("see", "patrz"), &expected, &[]);
}

#[test]
fn units_that_are_not_to_be_translated_stay() {
    let unit = "<trans-unit id=\"1\" translate=\"no\"><source>a</source></trans-unit>";
    let group =
        "<group translate=\"no\"><trans-unit id=\"2\"><source>a</source></trans-unit></group>";
    let input = document(&format!("{unit}{group}"));
    let (output, issues) = change(&XliffFilter::default(), &input, |xliff| {
        assert!(xliff.contains(">a</target>"));
        xliff.replace(">a</target>", ">b</target>")
    });
    assert_eq!(output, input);
    assert_eq!(issues, []);
}

/// Several units or files can have one name. They are told apart by their order.
#[test]
fn names_can_repeat() {
    let unit = |text: &str| format!("<trans-unit id=\"1\"><source>{text}</source></trans-unit>");
    let input = document(&[unit("one"), unit("two")].concat());
    let file = &input[input.find("<file").unwrap()..input.find("</xliff>").unwrap()];
    let second = file.replace("one", "three").replace("two", "four");
    let input = input.replace(file, &[file, &second].concat());
    let words = [("one", "1"), ("two", "2"), ("three", "3"), ("four", "4")];
    let (output, issues) = change(&XliffFilter::default(), &input, |xliff| {
        words.iter().fold(xliff, |xliff, (word, new)| {
            xliff.replace(&format!("{word}</target>"), &format!("{new}</target>"))
        })
    });
    assert_eq!(issues, []);
    let expected = words.iter().fold(input, |text, (word, new)| {
        let source = format!("<source>{word}</source>");
        let target = format!("{source}<target xml:lang=\"pl-PL\">{new}</target>");
        text.replace(&source, &target)
    });
    assert_eq!(output, expected);
}

/// The prefix of the elements, and a byte order mark, belong to the document.
#[test]
fn a_merge_writes_like_the_document() {
    let input = "\u{feff}<x:xliff xmlns:x=\"urn:oasis:names:tc:xliff:document:1.2\" version='1.2'>\r\n\
        <x:file original='a' source-language='en-US' datatype='plaintext'><x:body>\r\n\
        <x:trans-unit id='1'>\r\n  <x:source>a <x:g id='1'>b</x:g></x:source>\r\n</x:trans-unit>\r\n\
        </x:body></x:file></x:xliff>";
    let (output, issues) = change(&XliffFilter::default(), input, |xliff| {
        xliff.replace(">a <bpt", ">ą <bpt")
    });
    assert_eq!(issues, [IssueKind::SourceChanged]);
    let source = "<x:source>a <x:g id='1'>b</x:g></x:source>\r\n";
    let target = "  <x:target xml:lang=\"pl-PL\">ą <x:g id='1'>b</x:g></x:target>\r\n";
    let expected = input.replace(source, &format!("{source}{target}")).replace(
        "datatype='plaintext'>",
        "datatype='plaintext' target-language=\"pl-PL\">",
    );
    assert_eq!(output, expected);
}

#[test]
fn configurations_of_okapi_are_read() {
    let config = |text: &str| XliffConfig::from_params(&Params::parse(&format!("#v1\n{text}")));
    assert_eq!(config("").unwrap(), XliffConfig::default());
    let sdl = "useSdlXliffWriter.b=true\nsdlSegConfValue=Translated\npreserveSpaceByDefault.b=true\n\
               skipNoMrkSegSource.b=true\nuseTranslationTargetState.b=false";
    assert_eq!(config(sdl).unwrap(), XliffConfig::sdl());
    for option in [
        "useCodeFinder.b=true",
        "pcdataSubfilter=okf_html",
        "targetStateMode.i=1",
        "xtmAttributes.b=true",
    ] {
        let result = config(option);
        assert!(
            matches!(result, Err(FilterError::Unsupported(_))),
            "{option}"
        );
    }
}

#[test]
fn ids_come_from_the_configuration() {
    let units = "<group id=\"g\"><trans-unit id=\"1\"><source>a  b</source></trans-unit>\
                 <trans-unit id=\"1\"><source>c</source></trans-unit></group>";
    let config = XliffConfig {
        fallback_to_id: true,
        force_unique_ids: true,
        preserve_whitespace: true,
        ..XliffConfig::default()
    };
    let xliff = extract(&XliffFilter::new(config), &document(units));
    assert!(
        xliff.contains("<trans-unit id=\"1\" resname=\"1\""),
        "{xliff}"
    );
    assert!(xliff.contains("id=\"g-1\""), "{xliff}");
    assert!(xliff.contains(">a  b</source>"), "{xliff}");
}

#[test]
fn what_is_no_xliff_is_an_error() {
    let options = |original| Options {
        original,
        source_language: "en",
        target_language: Some("pl"),
        mime_type: XliffFilter::MIME_TYPE,
        encoding: "UTF-8",
        config_id: None,
    };
    let unit = "<trans-unit id=\"1\"><source>a</source></trans-unit>";
    let good = document(unit);
    let many = format!("<source>{}</source>", "<x id=\"1\"/>".repeat(7000));
    for bad in [
        "",
        "text",
        "<html/>",
        &good.replace("</file>", ""),
        &good.replace("</source>", "</g></source>"),
        &good.replace("version=\"1.2\"", "version=\"2.0\""),
        &good.replace("<source>a</source>", &many),
        &format!("<xliff version=\"1.2\">{unit}</xliff>"),
        &format!("<xliff version=\"1.2\"><group>{unit}</group></xliff>"),
        &good.replace("</file>", &format!("</file>{unit}")),
        // Okapi reads only what is well-formed.
        &good.replace("id=\"1\"", "id=\"1\" id=\"2\""),
        &good.replace("id=\"1\"", "id=\"1\"resname=\"b\""),
        &good.replace("id=\"1\"", "id=\"1\" p:a=\"b\""),
        &good.replace("id=\"1\"", "id=\"<\""),
        &good.replace("<source>a", "<source>a]]>"),
        &good.replace("</trans-unit>", "</trans-unit><?xml version=\"1.0\"?>"),
        &good.replace("</trans-unit>", "</trans-unit><!-- a -- b -->"),
        &format!("{good}text"),
        &format!("{good}{good}"),
        &format!("{good}<!DOCTYPE xliff>"),
        &format!(" <?xml version=\"1.0\"?>{good}"),
    ] {
        let result = XliffFilter::default().extract(bad, options("a.xlf"));
        let start: String = bad.chars().take(300).collect();
        assert!(result.is_err(), "{start}");
    }
    let other = "<e:group xmlns:e=\"e\"><e:trans-unit/></e:group><file ";
    for good in [&good, &good.replacen("<file ", other, 1)] {
        let result = XliffFilter::default().extract(good, options("a.xlf"));
        assert!(result.is_ok(), "{good}");
    }
}

/// Nothing takes more than linear time.
#[test]
fn hostile_input_does_not_take_long() {
    let start = std::time::Instant::now();
    let filter = XliffFilter::default();
    let depth = 5000;
    let nested = format!("{}a{}", "<g id=\"1\">".repeat(depth), "</g>".repeat(depth));
    let texts = [
        "<![CDATA[a]]>".repeat(100_000),
        "&amp;".repeat(300_000),
        (0..50_000)
            .map(|id| format!("<mrk mtype=\"seg\" mid=\"{id}\">a</mrk>"))
            .collect(),
        nested,
        format!(
            "<x id=\"1\"{}/>",
            (0..50_000)
                .map(|n| format!(" a{n}=\"\""))
                .collect::<String>()
        ),
        "<mrk mtype=\"term\">a</mrk>".repeat(3000),
    ];
    for text in texts {
        let unit = format!("<trans-unit id=\"1\"><source>{text}</source></trans-unit>");
        let input = document(&unit);
        let Ok(translated) = filter.extract(
            &input,
            Options {
                original: "",
                source_language: "en",
                target_language: Some("pl-PL"),
                mime_type: XliffFilter::MIME_TYPE,
                encoding: "UTF-8",
                config_id: None,
            },
        ) else {
            continue;
        };
        let translated = translated.replace('a', "b");
        if let Ok(translated) = TranslatedXliff::read(&translated) {
            let _ = filter.merge(&input, &translated);
        }
    }
    assert!(start.elapsed().as_secs() < 20);
}
