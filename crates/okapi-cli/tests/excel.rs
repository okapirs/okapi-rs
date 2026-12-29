//! Excel documents to XLIFF, checked against a file written by Tikal, and back.

use std::fs;
use std::process::Command;

const DOCUMENT: &[u8] = include_bytes!("golden/excel.xlsx");
const XLIFF: &str = include_str!("golden/excel.xlsx.xlf");

#[test]
fn the_xliff_is_the_one_tikal_writes_and_can_be_merged() {
    let directory = std::env::temp_dir().join(format!("okapi-rs-excel-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let okapi = |arguments: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_okapi-rs"));
        command.args(arguments).current_dir(&directory);
        command.output().unwrap()
    };
    fs::write(directory.join("excel.xlsx"), DOCUMENT).unwrap();
    let result = okapi(&["extract", "excel.xlsx", "-sl", "en", "-tl", "pl"]);
    assert!(result.status.success(), "{result:?}");
    let written = fs::read_to_string(directory.join("excel.xlsx.xlf")).unwrap();
    assert_eq!(written, XLIFF);

    // Without a translation, and into the same language, nothing changes.
    let same = &["extract", "excel.xlsx", "-sl", "en", "-o", "same.xlf"];
    assert!(okapi(same).status.success());
    let result = okapi(&["merge", "excel.xlsx", "same.xlf"]);
    assert!(result.status.success(), "{result:?}");
    let merged = fs::read(directory.join("excel.out.xlsx")).unwrap();
    assert!(merged == DOCUMENT);

    let translated = XLIFF.replace("<target xml:lang=\"pl\">", "<target xml:lang=\"pl\">Ż");
    fs::write(directory.join("pl.xlf"), &translated).unwrap();
    let result = okapi(&["merge", "excel.xlsx", "pl.xlf"]);
    assert!(result.status.success(), "{result:?}");
    let messages = String::from_utf8_lossy(&result.stderr);
    assert!(!messages.contains("warning"), "{messages}");
    let result = okapi(&["extract", "excel.out.xlsx", "-sl", "pl"]);
    assert!(result.status.success(), "{result:?}");
    let merged = fs::read_to_string(directory.join("excel.out.xlsx.xlf")).unwrap();
    assert_eq!(units(&merged, "source"), units(&translated, "target"));

    let result = okapi(&["merge", "excel.xlsx", "pl.xlf", "-c", "missing.fprm"]);
    assert!(!result.status.success());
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
fn a_configuration_of_okapi_works_the_same() {
    // This one has metadata, limits, colors, styles, addresses of links and rules for codes.
    let merged = check_configuration(
        "workbook",
        include_bytes!("golden/workbook.xlsx"),
        include_str!("golden/workbook.xlsx.xlf"),
        include_str!("golden/okf_openxml@workbook.fprm"),
    );
    assert_eq!(units(&merged.after, "source"), merged.translations);
}

#[test]
fn columns_can_have_the_translations_so_far() {
    let merged = check_configuration(
        "columns",
        include_bytes!("golden/columns.xlsx"),
        include_str!("golden/columns.xlsx.xlf"),
        include_str!("golden/okf_openxml@columns.fprm"),
    );
    // The source columns are the same.
    assert_eq!(units(&merged.after, "target"), merged.translations);
}

struct Merged {
    /// The XLIFF for the merged file.
    after: String,
    translations: Vec<String>,
}

/// Compares the XLIFF for a file with Tikal's, and merges it with translations.
fn check_configuration(name: &str, document: &[u8], expected: &str, config: &str) -> Merged {
    let directory = std::env::temp_dir().join(format!("okapi-rs-{name}-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let okapi = |arguments: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_okapi-rs"));
        command.args(arguments).current_dir(&directory);
        let result = command.output().unwrap();
        assert!(result.status.success(), "{result:?}");
    };
    let file = &*format!("{name}.xlsx");
    let options = &*format!("okf_openxml@{name}.fprm");
    fs::write(directory.join(file), document).unwrap();
    fs::write(directory.join(options), config).unwrap();
    let config_path = fs::canonicalize(&directory).unwrap().join(options);
    let read = |name: &str| {
        let xliff = fs::read_to_string(directory.join(name)).unwrap();
        xliff.replace(config_path.to_str().unwrap(), options)
    };
    okapi(&["extract", file, "-sl", "en", "-tl", "pl", "-c", options]);
    assert_eq!(read(&format!("{file}.xlf")), expected);

    let translated = expected.replace("<target xml:lang=\"pl\">", "<target xml:lang=\"pl\">Ż");
    fs::write(directory.join("pl.xlf"), &translated).unwrap();
    okapi(&["merge", file, "pl.xlf", "-c", options]);
    let merged = &*format!("{name}.out.xlsx");
    okapi(&["extract", merged, "-sl", "pl", "-tl", "pl", "-c", options]);
    let after = read(&format!("{merged}.xlf"));
    fs::remove_dir_all(&directory).unwrap();
    Merged {
        after,
        translations: units(&translated, "target"),
    }
}
