use okapi_openxml::{Archive, ZipError};

mod common;
use common::{Style, zip};

const FILES: [(&str, &str); 4] = [
    ("a.xml", "<a>first, first, first, first</a>"),
    ("dir/", ""),
    ("dir/ż.xml", "<b/>"),
    ("last", "last"),
];

fn styles() -> impl Iterator<Item = Style> {
    (0..32).map(|bits| Style {
        stored: bits & 1 != 0,
        descriptors: bits & 2 != 0,
        zip64: bits & 4 != 0,
        comment: if bits & 8 != 0 {
            "PK\x05\x06, a comment"
        } else {
            ""
        },
        needless_zip64_end: bits & 16 != 0,
    })
}

fn contents(input: &[u8]) -> Vec<(String, String)> {
    let archive = Archive::new(input).unwrap();
    let read = |i| String::from_utf8(archive.read(i).unwrap()).unwrap();
    let entries = archive.entries().iter().enumerate();
    entries
        .map(|(i, entry)| (entry.name().to_owned(), read(i)))
        .collect()
}

#[test]
fn archives_of_every_style_are_read() {
    for style in styles() {
        let input = zip(&FILES, style);
        let expected = FILES.map(|(name, content)| (name.to_owned(), content.to_owned()));
        assert_eq!(contents(&input), expected, "{style:?}");
        let archive = Archive::new(&input).unwrap();
        assert_eq!(archive.find("dir/ż.xml"), Some(2));
        assert_eq!(archive.find("DIR/ż.xml"), None);
        assert_eq!(archive.replace(&[]).unwrap(), input);
    }
}

#[test]
fn a_changed_archive_is_like_one_written_that_way() {
    let long = "<c>longer than before</c>".repeat(100);
    for style in styles() {
        let input = zip(&FILES, style);
        let archive = Archive::new(&input).unwrap();
        for changed in 0..FILES.len() {
            for content in ["", &long] {
                let mut files = FILES;
                files[changed].1 = content;
                let output = archive.replace(&[(changed, content.as_bytes())]).unwrap();
                let expected = zip(&files, style);
                assert_eq!(contents(&output), contents(&expected), "{style:?}");
                // Only a changed entry gets the usual form, with everything in its header.
                if style.stored && !style.descriptors && !style.zip64 {
                    assert_eq!(output, expected);
                }
            }
        }
    }
}

#[test]
fn unchanged_entries_keep_their_bytes() {
    for style in styles() {
        let input = zip(&FILES, style);
        let output = Archive::new(&input).unwrap();
        let output = output.replace(&[(2, b"changed")]).unwrap();
        // The third entry begins at the third header.
        let header = |bytes: &[u8], n: usize| {
            let mut headers = bytes.windows(4).enumerate();
            let mut headers = headers.by_ref().filter(|(_, bytes)| bytes == b"PK\x03\x04");
            headers.nth(n).unwrap().0
        };
        let directory = |bytes: &[u8]| {
            let mut headers = bytes.windows(4).enumerate();
            headers.find(|(_, bytes)| bytes == b"PK\x01\x02").unwrap().0
        };
        assert_eq!(input[..header(&input, 2)], output[..header(&output, 2)]);
        assert_eq!(
            input[header(&input, 3)..directory(&input)],
            output[header(&output, 3)..directory(&output)]
        );
    }
}

#[test]
fn the_last_of_equal_names_counts() {
    let input = zip(&[("a", "1"), ("b", "2"), ("a", "3")], Style::default());
    let archive = Archive::new(&input).unwrap();
    assert_eq!(archive.read(archive.find("a").unwrap()).unwrap(), b"3");
}

#[test]
fn broken_archives_are_refused() {
    let style = Style {
        stored: true,
        ..Style::default()
    };
    let input = zip(&FILES, style);
    for length in 0..input.len() {
        assert_eq!(
            Archive::new(&input[..length]).unwrap_err(),
            ZipError::NotZip
        );
    }
    let changed = |at: usize, value: u8| {
        let mut input = input.clone();
        input[at] = value;
        input
    };
    let read = |input: &[u8]| Archive::new(input).unwrap().read(0);
    let central = input.windows(4).position(|bytes| bytes == b"PK\x01\x02");
    let central = central.unwrap();
    let damaged = Err(ZipError::Damaged("a.xml".to_owned()));
    let unsupported = Err(ZipError::Unsupported("a.xml".to_owned()));
    let content = input
        .windows(5)
        .position(|bytes| bytes == b"first")
        .unwrap();
    assert_eq!(read(&changed(content, b'F')), damaged);
    assert_eq!(read(&changed(central + 24, 1)), damaged);
    assert_eq!(read(&changed(central + 10, 12)), unsupported);
    assert_eq!(read(&changed(central + 8, 1)), unsupported);
    // The first entry is said to be where the directory is.
    let moved = changed(central + 42, central as u8);
    assert!(matches!(read(&moved), Err(ZipError::Malformed(_))));

    // Two entries share their place, so changing one would change both.
    let second = central + 46 + "a.xml".len() + 6 + 4;
    let shared = changed(second + 42, 0);
    let shared = Archive::new(&shared).unwrap();
    assert!(matches!(
        shared.replace(&[(0, b"new")]),
        Err(ZipError::Malformed(_))
    ));
}

#[test]
fn the_directory_ends_where_the_end_begins() {
    let malformed = |input: &[u8]| matches!(Archive::new(input), Err(ZipError::Malformed(_)));
    let find = |input: &[u8], signature: &[u8]| {
        let mut places = input.windows(4).enumerate();
        places.rfind(|(_, bytes)| *bytes == signature).unwrap().0
    };
    for zip64 in [false, true] {
        let style = Style {
            zip64,
            ..Style::default()
        };
        let input = zip(&FILES, style);
        // Something in front, which Java makes up for.
        assert!(malformed(&[b"front", &input[..]].concat()));
        // Something between the directory and the end.
        let end = match zip64 {
            true => find(&input, b"PK\x06\x06"),
            false => find(&input, b"PK\x05\x06"),
        };
        let mut gap = input.clone();
        gap.splice(end..end, *b"gap");
        assert!(malformed(&gap));
    }

    // ZIP64 structures inside the comment of the last entry are not at the end of the
    // directory, whether the end refers to them or not.
    let input = zip(&FILES, Style::default());
    let central = find(&input, b"PK\x01\x02");
    let end = find(&input, b"PK\x05\x06");
    let start = input.windows(4).position(|bytes| bytes == b"PK\x01\x02");
    let start = start.unwrap() as u64;
    let length = end as u64 - start + 56 + 20;
    let mut fake = b"PK\x06\x06".to_vec();
    fake.resize(40, 0);
    fake.extend(length.to_le_bytes());
    fake.extend(start.to_le_bytes());
    fake.extend(b"PK\x06\x07\0\0\0\0");
    fake.extend((end as u64).to_le_bytes());
    fake.extend([1, 0, 0, 0]);
    let mut input = input.clone();
    input[central + 32] += fake.len() as u8;
    input[end + 12..end + 16].copy_from_slice(&(length as u32).to_le_bytes());
    input.splice(end..end, fake);
    let end = end + 76;
    let output = Archive::new(&input).unwrap().replace(&[(0, b"new")]);
    let output = output.unwrap();
    assert_eq!(Archive::new(&output).unwrap().read(0).unwrap(), b"new");
    input[end + 12..end + 20].fill(0xFF);
    assert!(malformed(&input));

    // Java ignores a ZIP64 end that contradicts the usual one, and follows the reference
    // to it even into the comment. Then it takes other bytes for the directory.
    let style = Style {
        needless_zip64_end: true,
        comment: "This is long enough for the end of a ZIP64 archive to fit into it.",
        ..Style::default()
    };
    let input = zip(&FILES, style);
    assert!(Archive::new(&input).is_ok());
    let record = find(&input, b"PK\x06\x06");
    let mut other_count = input.clone();
    other_count[record + 32] += 1;
    assert!(malformed(&other_count));
    let mut after = input.clone();
    let comment = find(&input, b"PK\x05\x06") + 22;
    after.copy_within(record..record + 56, comment);
    after[record + 56 + 8..][..8].copy_from_slice(&(comment as u64).to_le_bytes());
    assert!(malformed(&after));
}

#[test]
fn contents_that_shrink_a_lot_are_read() {
    let content = "a".repeat(3_000_000);
    let input = zip(&[("a", &content)], Style::default());
    let read = Archive::new(&input).unwrap().read(0).unwrap();
    assert!(read == content.as_bytes());
}

#[test]
fn wrong_sizes_are_noticed() {
    let content = "a".repeat(100_000);
    let input = zip(&[("a", &content)], Style::default());
    let central = input.windows(4).position(|bytes| bytes == b"PK\x01\x02");
    let at = central.unwrap() + 24;
    let damaged = ZipError::Damaged("a".to_owned());
    for (size, error) in [
        (0, &damaged),
        (99_999, &damaged),
        (100_001, &damaged),
        (0x7FFF_FFFF, &damaged),
        (0x8000_0000, &ZipError::TooLarge),
        (0xFFFF_FFFF, &ZipError::TooLarge),
    ] {
        let mut input = input.clone();
        input[at..at + 4].copy_from_slice(&u32::to_le_bytes(size));
        let read = Archive::new(&input).unwrap().read(0);
        assert_eq!(read.as_ref(), Err(error), "{size}");
    }
}

#[test]
fn an_archive_with_more_than_65535_entries() {
    let names: Vec<_> = (0..70_000).map(|i| i.to_string()).collect();
    let files: Vec<_> = names.iter().map(|name| (&**name, "x")).collect();
    let style = Style {
        stored: true,
        needless_zip64_end: true,
        ..Style::default()
    };
    let input = zip(&files, style);
    let output = Archive::new(&input).unwrap();
    let output = output.replace(&[(0, b"longer")]).unwrap();
    let mut changed = files.clone();
    changed[0].1 = "longer";
    assert!(output == zip(&changed, style));
}
