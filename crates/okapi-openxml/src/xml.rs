use std::ops::Range;

use okapi_core::Edits;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

/// What is wrong with a piece of XML, and the byte where it was noticed.
pub(crate) type XmlError = (usize, String);

/// Calls `found` for every element, whether empty or not.
pub(crate) fn elements(
    xml: &str,
    mut found: impl FnMut(&BytesStart<'_>) -> Result<(), String>,
) -> Result<(), XmlError> {
    nested_elements(xml, |tag, _| found(tag))
}

/// Does the same, and says how many others an element is in.
pub(crate) fn nested_elements(
    xml: &str,
    mut found: impl FnMut(&BytesStart<'_>, usize) -> Result<(), String>,
) -> Result<(), XmlError> {
    let mut reader = Reader::from_str(xml);
    let mut depth = 0_usize;
    loop {
        let event = reader.read_event();
        let at = reader.buffer_position() as usize;
        let fail = |message| (at.min(xml.len()), message);
        match event.map_err(|error| fail(error.to_string()))? {
            Event::Start(tag) => {
                found(&tag, depth).map_err(fail)?;
                depth += 1;
            }
            Event::Empty(tag) => found(&tag, depth).map_err(fail)?,
            // The parser refuses an end without a start.
            Event::End(_) => depth -= 1,
            Event::Eof if depth == 0 => return Ok(()),
            Event::Eof => return Err(fail("the document ends too early".to_owned())),
            _ => {}
        }
    }
}

/// The value of an attribute without a prefix.
pub(crate) fn attribute(tag: &BytesStart<'_>, name: &str) -> Result<Option<String>, String> {
    let attribute = tag.try_get_attribute(name).map_err(|e| e.to_string())?;
    let Some(attribute) = attribute else {
        return Ok(None);
    };
    match attribute.normalized_value(XmlVersion::Implicit1_0) {
        Ok(value) => Ok(Some(value.into_owned())),
        Err(error) => Err(error.to_string()),
    }
}

/// The value of an attribute that has to be there.
pub(crate) fn required(tag: &BytesStart<'_>, name: &str) -> Result<String, String> {
    attribute(tag, name)?.ok_or_else(|| {
        let tag = String::from_utf8_lossy(tag.local_name().into_inner()).into_owned();
        format!("a <{tag}> has no {name}")
    })
}

/// The byte where the outermost element starts.
pub(crate) fn root_at(xml: &str) -> Result<usize, XmlError> {
    let mut reader = Reader::from_str(xml);
    loop {
        let start = reader.buffer_position() as usize;
        match reader.read_event() {
            Ok(Event::Start(_) | Event::Empty(_)) => return Ok(start),
            Ok(Event::Eof) => return Err((xml.len(), "the document has no element".to_owned())),
            Ok(_) => {}
            Err(error) => return Err((start, error.to_string())),
        }
    }
}

/// The value of an attribute without a prefix in the tag at a byte of `xml`, and where it is.
pub(crate) fn attribute_at(
    xml: &str,
    at: usize,
    name: &str,
) -> Result<Option<(Range<usize>, String)>, XmlError> {
    let fail = |error: String| (at, error);
    let tag = read_tag(xml, at)?;
    for attribute in tag.attributes().with_checks(false) {
        let attribute = attribute.map_err(|error| fail(error.to_string()))?;
        if attribute.key.as_ref() == name.as_bytes() {
            // The parser returns a slice of the tag.
            let start = attribute.value.as_ptr() as usize - xml.as_ptr() as usize;
            let span = start..start + attribute.value.len();
            let value = attribute.normalized_value(XmlVersion::Implicit1_0);
            let value = value.map_err(|error| fail(error.to_string()))?;
            return Ok(Some((span, value.into_owned())));
        }
    }
    Ok(None)
}

/// Changes an attribute in the tag at a byte of `xml`, or adds it. `value` needs no escapes.
pub(crate) fn set_attribute(
    xml: &str,
    at: usize,
    name: &str,
    value: &str,
    edits: &mut Edits,
) -> Result<(), XmlError> {
    match attribute_at(xml, at, name)? {
        Some((span, _)) => edits.replace(xml, span, false, |output| output.push_str(value)),
        None => {
            let place = at + 1 + read_tag(xml, at)?.name().0.len();
            edits.replace(xml, place..place, false, |output| {
                output.push_str(&format!(" {name}=\"{value}\""));
            });
        }
    }
    Ok(())
}

/// The name of the element at a byte of `xml`, without its prefix.
pub(crate) fn name_at(xml: &str, at: usize) -> Result<String, XmlError> {
    let tag = read_tag(xml, at)?;
    Ok(String::from_utf8_lossy(tag.local_name().into_inner()).into_owned())
}

/// The name of the element at a byte of `xml`, without its prefix, and where it ends.
pub(crate) fn element_at(xml: &str, at: usize) -> Result<(String, usize), XmlError> {
    let fail = |error: quick_xml::Error| (at, error.to_string());
    let mut reader = Reader::from_str(&xml[at..]);
    let tag = match reader.read_event().map_err(fail)? {
        Event::Start(tag) => {
            reader.read_to_end(tag.name()).map_err(fail)?;
            tag
        }
        Event::Empty(tag) => tag,
        _ => return Err((at, "there is no tag".to_owned())),
    };
    let name = String::from_utf8_lossy(tag.local_name().into_inner()).into_owned();
    Ok((name, at + reader.buffer_position() as usize))
}

fn read_tag(xml: &str, at: usize) -> Result<BytesStart<'_>, XmlError> {
    match Reader::from_str(&xml[at..]).read_event() {
        Ok(Event::Start(tag) | Event::Empty(tag)) => Ok(tag),
        Ok(_) => Err((at, "there is no tag".to_owned())),
        Err(error) => Err((at, error.to_string())),
    }
}
