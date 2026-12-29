use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

use encoding_rs::{UTF_8, UTF_16BE, UTF_16LE};

use crate::Filter;

/// The encoding of a document, so that a merge can write what it read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Encoding {
    encoding: &'static encoding_rs::Encoding,
    /// Whether the document begins with a byte order mark.
    bom: bool,
}

impl Encoding {
    /// The encoding called `label` on the web, where for example `iso-8859-1` means
    /// windows-1252.
    pub fn for_label(label: &str) -> Option<Self> {
        let encoding = encoding_rs::Encoding::for_label_no_replacement(label.as_bytes())?;
        Some(Self {
            encoding,
            bom: false,
        })
    }

    pub fn name(self) -> &'static str {
        self.encoding.name()
    }

    pub fn is_utf16(self) -> bool {
        self.encoding == UTF_16LE || self.encoding == UTF_16BE
    }

    /// The reverse of [`decode`], byte order mark included. An encoding other than UTF-8
    /// and UTF-16 can lack characters, so for one the text comes back as an error.
    pub fn encode_unicode(self, text: String) -> Result<Vec<u8>, String> {
        let units = || {
            let mark = self.bom.then_some(0xFEFF);
            mark.into_iter().chain(text.encode_utf16())
        };
        match self.encoding {
            encoding if encoding == UTF_16LE => Ok(units().flat_map(u16::to_le_bytes).collect()),
            encoding if encoding == UTF_16BE => Ok(units().flat_map(u16::to_be_bytes).collect()),
            encoding if encoding != UTF_8 => Err(text),
            _ if self.bom => Ok([b"\xEF\xBB\xBF", text.as_bytes()].concat()),
            _ => Ok(text.into_bytes()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InputError {
    Invalid(Encoding),
    UnknownEncoding(String),
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(encoding) => write!(f, "the input is not valid {}", encoding.name()),
            Self::UnknownEncoding(label) => write!(f, "unknown encoding '{label}'"),
        }
    }
}

impl std::error::Error for InputError {}

/// Decodes a document: UTF-8, or UTF-16 announced by a byte order mark.
pub fn decode(bytes: &[u8]) -> Result<(Cow<'_, str>, Encoding), InputError> {
    decode_as(bytes, "UTF-8")
}

/// Decodes a document in the encoding called `label`, see [`Encoding::for_label`].
/// A byte order mark overrides it.
pub fn decode_as<'b>(bytes: &'b [u8], label: &str) -> Result<(Cow<'b, str>, Encoding), InputError> {
    let (encoding, bytes) = match encoding_rs::Encoding::for_bom(bytes) {
        Some((encoding, length)) => {
            let bom = true;
            (Encoding { encoding, bom }, &bytes[length..])
        }
        None => match Encoding::for_label(label) {
            Some(encoding) => (encoding, bytes),
            None => return Err(InputError::UnknownEncoding(label.to_owned())),
        },
    };
    let text = encoding
        .encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .ok_or(InputError::Invalid(encoding))?;
    Ok((text, encoding))
}

/// The reverse of [`decode_as`], byte order mark included. `filter` says how to write
/// characters that the encoding does not have.
///
/// A few encodings, such as Shift_JIS, have more than one way to write some characters.
/// Those are written in the usual way, whatever the input had.
pub fn encode(filter: &dyn Filter, text: String, encoding: Encoding) -> Vec<u8> {
    let text = match encoding.encode_unicode(text) {
        Ok(bytes) => return bytes,
        Err(text) => text,
    };
    let encoding = encoding.encoding;
    // Some encoders write a similar character for one they lack: for `¥`, Shift_JIS
    // gets the byte that is a backslash. Only decoding shows that.
    let survives = |text: &str| {
        let (bytes, _, incomplete) = encoding.encode(text);
        let decode = || encoding.decode_without_bom_handling(&bytes).0 == text;
        (!incomplete && decode()).then(|| bytes.into_owned())
    };
    if let Some(bytes) = survives(&text) {
        return bytes;
    }
    let mut missing = HashMap::new();
    let mut is_missing = |c: char| {
        *missing
            .entry(c)
            .or_insert_with(|| survives(c.encode_utf8(&mut [0; 4])).is_none())
    };
    let mut escape = filter.escaper(&text);
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    for (at, c) in text.char_indices() {
        if !c.is_ascii() && is_missing(c) {
            output.push_str(&text[copied..at]);
            output.push_str(&escape(at, c));
            copied = at + c.len_utf8();
        }
    }
    output.push_str(&text[copied..]);
    encoding.encode(&output).0.into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_are_found_by_mark_and_label() {
        for (bytes, label, text, name, bom) in [
            (&b"caf\xE9"[..], "ISO-8859-1", "café", "windows-1252", false),
            (b"\xEF\xBB\xBFa", "ISO-8859-1", "a", "UTF-8", true),
            (b"\xFF\xFEa\0", "UTF-8", "a", "UTF-16LE", true),
            (b"a\0", "UTF-16LE", "a", "UTF-16LE", false),
            (b"\0a", "UTF-16BE", "a", "UTF-16BE", false),
            (
                b"\x1B$B$\"\x1B(B",
                "ISO-2022-JP",
                "あ",
                "ISO-2022-JP",
                false,
            ),
        ] {
            let (found, encoding) = decode_as(bytes, label).unwrap();
            assert_eq!(
                (found.as_ref(), encoding.name(), encoding.bom),
                (text, name, bom)
            );
        }
        assert!(decode_as(b"", "klingon").is_err());
    }

    /// A filter without a way to write what an encoding lacks.
    struct Plain;

    impl Filter for Plain {
        fn id(&self) -> &'static str {
            "plain"
        }

        fn mime_type(&self) -> &'static str {
            "text/plain"
        }

        fn extract<'a>(
            &self,
            _: &'a str,
            _: &mut dyn FnMut(crate::Event<'a>),
        ) -> Result<(), crate::FilterError> {
            Ok(())
        }

        fn encode(
            &self,
            _: &str,
            _: &crate::TextUnit<'_>,
            _: &crate::TextFragment<'_>,
            _: &mut crate::Output<'_>,
        ) {
        }

        fn escaper<'d>(&self, _: &'d str) -> crate::Escaper<'d> {
            Box::new(|at, c| format!("[{at}:{:x}]", c as u32))
        }
    }

    #[test]
    fn every_encoding_survives_a_round_trip() {
        for (bytes, label) in [
            (&b"caf\xE9"[..], "ISO-8859-1"),
            (b"\xEF\xBB\xBFa\xC4\x85", "UTF-8"),
            (b"\xFF\xFEa\0\x3D\xD8\x00\xDE", "UTF-16"),
            (b"\xFE\xFF\0a", "UTF-16"),
            (b"a\0", "UTF-16LE"),
            (b"\0a", "UTF-16BE"),
            (b"\x1B$B$\"\x1B(B", "ISO-2022-JP"),
            (b"\x82\xA0\\", "Shift_JIS"),
        ] {
            let (text, encoding) = decode_as(bytes, label).unwrap();
            assert_eq!(encode(&Plain, text.into_owned(), encoding), bytes);
        }
    }

    #[test]
    fn what_an_encoding_lacks_or_replaces_is_escaped() {
        for (text, label, expected) in [
            ("é→é", "ISO-8859-1", &b"\xE9[2:2192]\xE9"[..]),
            ("¥あ‾", "Shift_JIS", b"[0:a5]\x82\xA0[5:203e]"),
            ("¥あ", "EUC-JP", b"[0:a5]\xA4\xA2"),
        ] {
            let encoding = Encoding::for_label(label).unwrap();
            assert_eq!(encode(&Plain, text.to_owned(), encoding), expected);
        }
    }

    #[test]
    fn invalid_input_is_an_error() {
        assert!(decode(b"caf\xE9").is_err());
        assert!(decode(b"\xFF\xFEa").is_err());
    }
}
