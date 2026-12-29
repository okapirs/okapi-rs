//! PowerPoint documents to XLIFF, checked against files written by Tikal, and back.

use std::fs;
use std::process::Command;

/// Compares the XLIFF for a file with Tikal's, and merges it with and without translations.
fn check(name: &str, document: &[u8], expected: &str, config: Option<&str>) {
    let directory = std::env::temp_dir().join(format!("okapi-rs-{name}-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let options = &*format!("okf_openxml@{name}.fprm");
    let okapi = |arguments: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_okapi-rs"));
        command.args(arguments).current_dir(&directory);
        if config.is_some() {
            command.args(["-c", options]);
        }
        let result = command.output().unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8_lossy(&result.stderr).into_owned()
    };
    let file = &*format!("{name}.pptx");
    let merged = &*format!("{name}.out.pptx");
    fs::write(directory.join(file), document).unwrap();
    fs::write(directory.join(options), config.unwrap_or_default()).unwrap();
    let config_path = fs::canonicalize(&directory).unwrap().join(options);
    let read = |name: &str| {
        let xliff = fs::read_to_string(directory.join(name)).unwrap();
        xliff.replace(config_path.to_str().unwrap(), options)
    };
    okapi(&["extract", file, "-sl", "en", "-tl", "pl"]);
    assert_eq!(read(&format!("{file}.xlf")), expected);

    // Without a translation, and into the same language, nothing changes.
    okapi(&["extract", file, "-sl", "en", "-o", "same.xlf"]);
    okapi(&["merge", file, "same.xlf"]);
    assert!(fs::read(directory.join(merged)).unwrap() == document);

    let translated = expected.replace("<target xml:lang=\"pl\">", "<target xml:lang=\"pl\">Ż");
    fs::write(directory.join("pl.xlf"), &translated).unwrap();
    let messages = okapi(&["merge", file, "pl.xlf"]);
    assert!(!messages.contains("warning"), "{messages}");
    okapi(&["extract", merged, "-sl", "pl"]);
    let after = read(&format!("{merged}.xlf"));
    assert_eq!(units(&after, "source"), units(&translated, "target"));
    fs::remove_dir_all(&directory).unwrap();
}

/// The texts of all units, whose language is Polish.
fn units(xliff: &str, element: &str) -> Vec<String> {
    let start = format!("<{element} xml:lang=\"pl\">");
    let end = format!("</{element}>");
    let texts = xliff.split(&start).skip(1);
    let texts = texts.map(|text| text.split(&end).next().unwrap().to_owned());
    texts.collect()
}

#[test]
fn the_xliff_is_the_one_tikal_writes_and_can_be_merged() {
    check(
        "powerpoint",
        include_bytes!("golden/powerpoint.pptx"),
        include_str!("golden/powerpoint.pptx.xlf"),
        None,
    );
}

#[test]
fn a_configuration_of_okapi_works_the_same() {
    // This one has another order, addresses of links, hidden shapes, texts and numbers that
    // charts copied from their workbook, and a rule for codes.
    check(
        "slides",
        include_bytes!("golden/slides.pptx"),
        include_str!("golden/slides.pptx.xlf"),
        Some(include_str!("golden/okf_openxml@slides.fprm")),
    );
}
