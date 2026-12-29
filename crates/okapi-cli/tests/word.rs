//! Word documents to XLIFF, checked against a file written by Tikal.

use std::fs;
use std::process::Command;

const DOCUMENT: &[u8] = include_bytes!("golden/word.docx");
const XLIFF: &str = include_str!("golden/word.docx.xlf");
/// With texts of lists, addresses of links and rules for codes.
const OPTIONS: &[u8] = include_bytes!("golden/options.docx");
const OPTIONS_XLIFF: &str = include_str!("golden/options.docx.xlf");
const CONFIG: &str = include_str!("golden/okf_openxml@options.fprm");
/// Okapi leaves out the body of a template, and this one has nothing else.
const TEMPLATE: &[u8] = include_bytes!("golden/template.dotx");
const TEMPLATE_XLIFF: &str = include_str!("golden/template.dotx.xlf");

#[test]
fn the_xliff_is_the_one_tikal_writes() {
    let directory = std::env::temp_dir().join(format!("okapi-rs-word-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let okapi = |arguments: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_okapi-rs"));
        command.args(arguments).current_dir(&directory);
        command.output().unwrap()
    };
    // The extension can be anything if the format is given.
    fs::write(directory.join("word.docx"), DOCUMENT).unwrap();
    fs::write(directory.join("word.bin"), DOCUMENT).unwrap();
    for arguments in [&["word.docx"][..], &["word.bin", "-f", "docx"]] {
        let result = okapi(&[&["extract", "-sl", "en", "-tl", "pl"], arguments].concat());
        assert!(result.status.success(), "{result:?}");
        let written = directory.join(format!("{}.xlf", arguments[0]));
        assert_eq!(fs::read_to_string(written).unwrap(), XLIFF);
    }

    fs::write(directory.join("template.dotx"), TEMPLATE).unwrap();
    let result = okapi(&["extract", "template.dotx", "-sl", "EN", "-tl", "pl_PL"]);
    assert!(result.status.success(), "{result:?}");
    let written = fs::read_to_string(directory.join("template.dotx.xlf")).unwrap();
    assert_eq!(written, TEMPLATE_XLIFF);

    let config = "okf_openxml@options.fprm";
    fs::write(directory.join("options.docx"), OPTIONS).unwrap();
    fs::write(directory.join(config), CONFIG).unwrap();
    let languages = ["-sl", "en", "-tl", "pl", "-c", config];
    let result = okapi(&[&["extract", "options.docx"][..], &languages].concat());
    assert!(result.status.success(), "{result:?}");
    let written = fs::read_to_string(directory.join("options.docx.xlf")).unwrap();
    let config_path = fs::canonicalize(&directory).unwrap().join(config);
    let written = written.replace(config_path.to_str().unwrap(), config);
    assert_eq!(written, OPTIONS_XLIFF);
    // Only the marks of the language change.
    let result = okapi(&["merge", "options.docx", "options.docx.xlf", "-c", config]);
    assert!(result.status.success(), "{result:?}");
    let messages = String::from_utf8_lossy(&result.stderr);
    assert!(!messages.contains("warning"), "{messages}");

    // Without a translation, and into the same language, nothing changes.
    let same = &["extract", "word.docx", "-sl", "en", "-o", "same.xlf"];
    assert!(okapi(same).status.success());
    let result = okapi(&["merge", "word.docx", "same.xlf"]);
    assert!(result.status.success(), "{result:?}");
    let merged = fs::read(directory.join("word.out.docx")).unwrap();
    assert_eq!(merged, DOCUMENT);

    let translated = XLIFF.replace("<target xml:lang=\"pl\">", "<target xml:lang=\"pl\">Ż");
    fs::write(directory.join("pl.xlf"), &translated).unwrap();
    let result = okapi(&["merge", "word.docx", "pl.xlf"]);
    assert!(result.status.success(), "{result:?}");
    let result = okapi(&["extract", "word.out.docx", "-sl", "pl"]);
    assert!(result.status.success(), "{result:?}");
    let merged = fs::read_to_string(directory.join("word.out.docx.xlf")).unwrap();
    let units = |xliff: &str, element: &str| {
        let (start, end) = (
            format!("<{element} xml:lang=\"pl\">"),
            format!("</{element}>"),
        );
        let texts = xliff.split(&start).skip(1);
        let texts = texts.map(|text| text.split(&end).next().unwrap().to_owned());
        texts.collect::<Vec<_>>()
    };
    assert_eq!(units(&merged, "source"), units(&translated, "target"));
    fs::remove_dir_all(&directory).unwrap();
}
