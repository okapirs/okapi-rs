//! What the filters for all kinds of documents have in common.

use okapi_core::{Edits, FilterError, Group, TextUnit};

use crate::package::{PackageError, Part};
use crate::xml::XmlError;

/// What a document consists of, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PartEvent<'a> {
    /// The path of the part that the units after this are in. It can have none.
    StartPart(&'a str),
    TextUnit(TextUnit<'a>),
    /// The start of texts that belong together: a worksheet, or a row of it.
    StartGroup(Group<'a>),
    EndGroup,
}

/// A part with its name and changes, or nothing if it stays the same.
pub(crate) fn edited(
    name: &str,
    part: Part,
    edits: Edits,
) -> Result<Option<(String, Vec<u8>)>, PackageError> {
    if edits.is_empty() {
        return Ok(None);
    }
    let text = edits
        .apply(&part.text)
        .map_err(|error| PackageError::Part {
            part: name.to_owned(),
            error,
        })?;
    let encoding = part.encoding;
    Ok(Some((
        name.to_owned(),
        Part { text, encoding }.into_bytes(),
    )))
}

/// The error in the XML of a part.
pub(crate) fn malformed(part: &str, xml: &str, (at, message): XmlError) -> PackageError {
    PackageError::Part {
        part: part.to_owned(),
        error: FilterError::syntax_at(xml, at, message),
    }
}

/// The start of the identifiers in a part: a hash of its path, made negative, as in Okapi.
pub(crate) fn part_id(name: &str) -> String {
    let add = |hash: i32, unit| hash.wrapping_mul(31).wrapping_add(i32::from(unit));
    let hash = name.encode_utf16().fold(0_i32, add);
    format!("N{:X}", if hash > 0 { -hash } else { hash })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_start_with_a_hash_of_the_path() {
        assert_eq!(part_id("word/document.xml"), "NFDBB2FA9");
        // The plain hash is a positive number.
        assert_eq!(part_id("word/footnotes.xml"), "N98587F89");
    }
}
