//! The texts and numbers in a chart that it copied from its workbook.

use std::sync::Arc;

use okapi_core::{Note, ResourceId, UnitMeta};

use crate::part::is_whitespace;
use crate::strings::plain_unit;
use crate::tokens::{Cursor, Kind, Tokens};
use crate::units::PlacedUnit;
use crate::xml::XmlError;

/// The longest text that a note repeats for each value. A number format has at most 255 characters.
const MAX_REPEATED: usize = 1_000;

/// The units for the values in a `<c:strCache>` or `<c:numCache>`, whose identifiers start with
/// `id` and have numbers after `number`. `source` is the path of the workbook. The rules for codes
/// do not count for them.
pub(crate) fn read<'t>(
    tokens: &Tokens<'t>,
    cache: usize,
    (id, number): (&str, u32),
    source: &str,
) -> Result<Vec<PlacedUnit<'t>>, XmlError> {
    let has_numbers = tokens.local(cache) == "numCache";
    let note = |text: String| Note {
        from: None,
        annotates_source: false,
        text,
    };
    let meta = |notes| {
        Some(Arc::new(UnitMeta {
            notes,
            ..UnitMeta::default()
        }))
    };
    let of_source = Some(source).filter(|source| source.len() <= MAX_REPEATED);
    let of_source = of_source.map(|source| note(format!("Source: {source}")));
    let mut of_value = meta(of_source.iter().cloned().collect());
    let mut units = Vec::new();
    let mut number = number;
    let mut inside = Cursor::new(cache + 1..tokens.partner(cache));
    while let Some(token) = inside.next() {
        let local = tokens.local(token);
        let is_format = local == "formatCode" && has_numbers;
        if tokens.kind(token) != Kind::Start || !(local == "v" || is_format) {
            continue;
        }
        // An element in this one is a part of its text.
        inside.skip_to(tokens.partner(token));
        let Some(mut placed) = plain_unit(tokens, token, "", None)? else {
            continue;
        };
        let text = &placed.unit.source.text;
        if text.chars().all(is_whitespace) {
            continue;
        }
        number += 1;
        if is_format {
            let of_format = (text.len() <= MAX_REPEATED)
                .then(|| note(format!("Number formatted with formatCode: {text}.")));
            of_value = meta(of_source.iter().cloned().chain(of_format).collect());
        }
        let unit = &mut placed.unit;
        unit.id = ResourceId::named(format!("{id}-tu{number}"));
        if has_numbers {
            unit.unit_type = Some(if is_format { "formatCode" } else { "v" }.into());
        }
        unit.meta = match is_format {
            true => meta(vec![note(FORMAT_NOTE.to_owned())]),
            false => of_value.clone(),
        };
        units.push(placed);
    }
    Ok(units)
}

const FORMAT_NOTE: &str = "This text unit was created from a <c:numCache> element with a \
     <c:formatCode> child element.";
