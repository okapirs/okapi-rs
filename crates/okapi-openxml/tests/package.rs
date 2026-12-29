use okapi_openxml::{DocumentKind, Package, PackageError, relationships_part};

mod common;
use common::{Style, zip};

const TYPES: &str = r#"<?xml version="1.0"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="xml" ContentType="application/xml"/>
  <Default Extension="rels" ContentType="rels"></Default>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;
const TRANSITIONAL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships";

fn relationships(content: &str) -> String {
    format!(
        r#"<r:Relationships xmlns:r="http://schemas.openxmlformats.org/package/2006/relationships">{content}</r:Relationships>"#
    )
}

fn root(namespace: &str, target: &str) -> String {
    relationships(&format!(
        r#"<r:Relationship Id="r1" Type="{namespace}/officeDocument" Target="{target}"/>"#
    ))
}

#[test]
fn the_main_part_is_found() {
    for (namespace, target) in [
        (TRANSITIONAL, "word/document.xml"),
        (TRANSITIONAL, "/word/document.xml"),
        (STRICT, "./other/../word/document.xml"),
    ] {
        let root = root(namespace, target);
        let input = zip(
            &[
                ("[Content_Types].xml", TYPES),
                ("_rels/.rels", &root),
                ("word/document.xml", "\u{FEFF}<w/>"),
            ],
            Style::default(),
        );
        let package = Package::new(&input).unwrap();
        assert_eq!(package.kind(), DocumentKind::Word);
        assert_eq!(package.main_part(), "word/document.xml");
        assert_eq!(package.namespace(), namespace);
        let main = package.read(package.main_part()).unwrap();
        assert_eq!((&*main.text, main.encoding.name()), ("<w/>", "UTF-8"));
    }
}

#[test]
fn content_types_and_relationships() {
    let root = root(TRANSITIONAL, "word/document.xml");
    let document = relationships(&format!(
        r#"<r:Relationship Id="a" Type="{TRANSITIONAL}/styles" Target="styles.xml"/>
        <r:Relationship Id="b" Type="{TRANSITIONAL}/hyperlink" Target="../a?x=1&amp;y" TargetMode="External"></r:Relationship>
        <r:Relationship Id="c" Type="{TRANSITIONAL}/customXml" Target="../customXml/item1.xml" TargetMode="Internal"/>"#
    ));
    let input = zip(
        &[
            ("[Content_Types].xml", TYPES),
            ("_rels/.rels", &root),
            ("word/document.xml", "<w/>"),
            ("word/_rels/document.xml.rels", &document),
        ],
        Style::default(),
    );
    let package = Package::new(&input).unwrap();
    assert_eq!(package.content_type("word/styles.xml"), "application/xml");
    assert_eq!(package.content_type("_rels/.rels"), "rels");
    assert_eq!(
        package.content_type("image.png"),
        "application/octet-stream"
    );

    let relationships = package.relationships("word/document.xml").unwrap();
    let targets: Vec<_> = relationships
        .iter()
        .map(|r| (&*r.id, &*r.target, r.is_external))
        .collect();
    let expected = [
        ("a", "word/styles.xml", false),
        ("b", "../a?x=1&y", true),
        ("c", "customXml/item1.xml", false),
    ];
    assert_eq!(targets, expected);
    let styles: Vec<_> = relationships.of_type(TRANSITIONAL, "/styles").collect();
    assert_eq!(styles[0].id, "a");
    assert_eq!(styles.len(), 1);
    assert_eq!(relationships.of_type(STRICT, "/styles").count(), 0);
    assert_eq!(
        package
            .relationships("word/styles.xml")
            .unwrap()
            .iter()
            .count(),
        0
    );
    assert_eq!(relationships_part("a/b/c.xml"), "a/b/_rels/c.xml.rels");
}

#[test]
fn parts_are_replaced_by_path() {
    let root = root(TRANSITIONAL, "word/document.xml");
    let files = [
        ("[Content_Types].xml", TYPES),
        ("_rels/.rels", &root),
        ("word/document.xml", "<w/>"),
    ];
    let input = zip(&files, Style::default());
    let package = Package::new(&input).unwrap();
    assert_eq!(package.replace(&[]).unwrap(), input);
    let output = package
        .replace(&[("word/document.xml", b"<new/>")])
        .unwrap();
    let changed = Package::new(&output).unwrap();
    assert_eq!(changed.read("word/document.xml").unwrap().text, "<new/>");
    assert_eq!(changed.read("_rels/.rels").unwrap().text, root);
    assert_eq!(
        package.replace(&[("word/none.xml", b"")]),
        Err(PackageError::MissingPart("word/none.xml".to_owned()))
    );
}

#[test]
fn other_files_are_refused() {
    let error = |files: &[(&str, &str)]| {
        let input = zip(files, Style::default());
        Package::new(&input).unwrap_err()
    };
    let compound = Package::new(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1...").unwrap_err();
    assert_eq!(compound, PackageError::EncryptedOrBinary);
    assert_eq!(error(&[("a.txt", "")]), PackageError::NoMainPart);
    let main = root(TRANSITIONAL, "a.xml");
    assert_eq!(
        error(&[("_rels/.rels", &main)]),
        PackageError::MissingPart("a.xml".to_owned())
    );
    assert_eq!(
        error(&[("_rels/.rels", &main), ("a.xml", "")]),
        PackageError::MissingPart("[Content_Types].xml".to_owned())
    );
    let with_types = |xml: &str| {
        error(&[
            ("_rels/.rels", &main),
            ("[Content_Types].xml", xml),
            ("a.xml", ""),
        ])
    };
    assert_eq!(
        with_types(TYPES),
        PackageError::UnknownKind("application/xml".to_owned())
    );
    for (xml, message) in [
        (
            "<a>\n<Default Extension='x'/></a>",
            "a <Default> has no ContentType",
        ),
        ("<a>\n<b></a>", "expected `</b>`"),
        ("<a>\n", "ends too early"),
    ] {
        let error = with_types(xml).to_string();
        assert!(error.starts_with("[Content_Types].xml: "), "{error}");
        assert!(error.contains(message), "{error}");
    }
}
