//! Writes ZIP files in the different ways that programs do.

use std::io::Write;

use flate2::{Compression, Crc, write::DeflateEncoder};

#[derive(Debug, Clone, Copy, Default)]
pub struct Style {
    pub stored: bool,
    /// The lengths follow the content, as when a program writes without seeking.
    pub descriptors: bool,
    /// All numbers are in the ZIP64 structures.
    pub zip64: bool,
    /// There are ZIP64 structures at the end, although the numbers are in the usual place.
    pub needless_zip64_end: bool,
    pub comment: &'static str,
}

pub fn zip(files: &[(&str, &str)], style: Style) -> Vec<u8> {
    let mut output = Vec::new();
    let mut directory = Vec::new();
    for (name, content) in files {
        let start = output.len() as u64;
        let data = match style.stored {
            true => content.as_bytes().to_vec(),
            false => {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
                encoder.write_all(content.as_bytes()).unwrap();
                encoder.finish().unwrap()
            }
        };
        let mut crc = Crc::new();
        crc.update(content.as_bytes());
        let crc = crc.sum().to_le_bytes();
        let lengths = [data.len() as u64, content.len() as u64];
        let narrow = |number: u64| match style.zip64 {
            true => [0xFF; 4],
            false => (number as u32).to_le_bytes(),
        };
        let numbers = [crc, narrow(lengths[0]), narrow(lengths[1])].concat();
        let kind = [
            if style.zip64 { 45 } else { 20 },
            0,
            u8::from(style.descriptors) << 3,
            0x08,
            u8::from(!style.stored) << 3,
            0,
            // The time and date.
            1,
            2,
            3,
            4,
        ];
        let name_length = (name.len() as u16).to_le_bytes();
        // The length, a field that has to survive, and the numbers.
        let extra = |numbers: &[u64]| {
            let mut extra = b"UT\x02\0ab".to_vec();
            if style.zip64 {
                extra.extend([1, 0, numbers.len() as u8 * 8, 0]);
                extra.extend(numbers.iter().flat_map(|number| number.to_le_bytes()));
            }
            [&(extra.len() as u16).to_le_bytes()[..], &extra].concat()
        };

        let local = extra(&[lengths[1], lengths[0]]);
        output.extend(b"PK\x03\x04");
        output.extend(kind);
        output.extend(match style.descriptors {
            true => &[0; 12],
            false => &numbers[..],
        });
        output.extend(name_length);
        output.extend(&local[..2]);
        output.extend(name.as_bytes());
        output.extend(&local[2..]);
        output.extend(data);
        if style.descriptors {
            output.extend(b"PK\x07\x08");
            output.extend(&numbers);
        }

        let central = extra(&[lengths[1], lengths[0], start]);
        directory.extend(b"PK\x01\x02\x14\0");
        directory.extend(kind);
        directory.extend(&numbers);
        directory.extend(name_length);
        directory.extend(&central[..2]);
        directory.extend([4, 0, 0, 0, 0, 0, 5, 6, 7, 8]);
        directory.extend(narrow(start));
        directory.extend(name.as_bytes());
        directory.extend(&central[2..]);
        directory.extend(b"note");
    }

    let count = u16::try_from(files.len()).unwrap_or(u16::MAX);
    let start = output.len() as u64;
    let length = directory.len() as u64;
    output.extend(directory);
    if style.zip64 || style.needless_zip64_end {
        let end = output.len() as u64;
        output.extend(b"PK\x06\x06\x2C\0\0\0\0\0\0\0\x2D\0\x2D\0\0\0\0\0\0\0\0\0");
        let count = files.len() as u64;
        for number in [count, count, length, start] {
            output.extend(number.to_le_bytes());
        }
        output.extend(b"PK\x06\x07\0\0\0\0");
        output.extend(end.to_le_bytes());
        output.extend([1, 0, 0, 0]);
    }
    output.extend(b"PK\x05\x06\0\0\0\0");
    output.extend(count.to_le_bytes());
    output.extend(count.to_le_bytes());
    for number in [length, start] {
        output.extend(match style.zip64 {
            true => [0xFF; 4],
            false => (number as u32).to_le_bytes(),
        });
    }
    output.extend((style.comment.len() as u16).to_le_bytes());
    output.extend(style.comment.as_bytes());
    output
}
