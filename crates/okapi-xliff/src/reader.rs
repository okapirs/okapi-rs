use std::collections::HashMap;
use std::fmt;

use okapi_core::{Code, CodeKind, TextFragment, TranslatedUnit, Translations};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReadError {
    Xml {
        offset: u64,
        message: String,
    },
    UnexpectedEnd,
    /// The root element is not the `<xliff>` of version 1.
    NotXliff,
    /// A `<trans-unit>` without an id.
    MissingId,
    /// Two units of a file share an id, so it is unclear which one to merge.
    DuplicateId(String),
    UnknownEntity(String),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Xml { offset, message } => write!(f, "invalid XML at byte {offset}: {message}"),
            Self::UnexpectedEnd => f.write_str("the XLIFF ends too early"),
            Self::NotXliff => f.write_str("this is not an XLIFF 1.x file"),
            Self::MissingId => f.write_str("a <trans-unit> has no id"),
            Self::DuplicateId(id) => write!(f, "the unit id '{id}' appears more than once"),
            Self::UnknownEntity(name) => write!(f, "unknown entity '&{name};'"),
        }
    }
}

impl std::error::Error for ReadError {}

type Result<T> = std::result::Result<T, ReadError>;

/// Reads the text units of an XLIFF 1.2 file for [`okapi_core::merge`].
///
/// Segment and other markers are dropped, leaving their content. Alternative
/// translations, notes and context are ignored.
pub fn read(xliff: &str) -> Result<Translations> {
    // It takes time to know the files of all units, and nearly no document needs it.
    match read_units(xliff, None) {
        Err(ReadError::DuplicateId(_)) => read_units(xliff, Some(Files::new())),
        result => result,
    }
}

/// What to know about the files of units if several can have one with the same id. The names of
/// files can be long, so they have numbers here.
struct Files {
    /// The first one is for units outside of a file.
    names: Vec<String>,
    /// The last file that has a unit with an id.
    of_units: HashMap<String, usize>,
    /// The units whose id is there in several files.
    repeated: HashMap<usize, HashMap<String, TranslatedUnit>>,
}

impl Files {
    fn new() -> Self {
        Self {
            names: vec![String::new()],
            of_units: HashMap::new(),
            repeated: HashMap::new(),
        }
    }

    /// The units that are repeated, by the names of their files.
    fn into_repeated(self) -> Result<HashMap<String, HashMap<String, TranslatedUnit>>> {
        let mut repeated: HashMap<_, HashMap<_, _>> = HashMap::new();
        let mut of_files = self.repeated;
        for (number, name) in self.names.into_iter().enumerate() {
            let Some(units) = of_files.remove(&number) else {
                continue;
            };
            // Two of them can have the same name.
            let known = repeated.entry(name).or_default();
            // The map has them in any order, but the error should always be the same.
            let twice = units.keys().filter(|&id| known.contains_key(id)).min();
            if let Some(id) = twice {
                return Err(ReadError::DuplicateId(id.clone()));
            }
            known.extend(units);
        }
        Ok(repeated)
    }
}

/// Reads the text units. `files` is there if units with the same id can be in different files.
fn read_units(xliff: &str, mut files: Option<Files>) -> Result<Translations> {
    let mut reader = UnitReader {
        xml: Reader::from_str(xliff),
        depth: 0,
    };
    reader.xml.config_mut().expand_empty_elements = true;
    let mut translations = Translations::default();
    let mut current: Option<(String, TranslatedUnit)> = None;
    reader.root()?;
    loop {
        match reader.next()? {
            Event::Start(tag) => match (tag.local_name().as_ref(), &mut current) {
                (b"file", _) => {
                    translations.source_language = reader.attribute(&tag, "source-language")?;
                    translations.target_language = reader.attribute(&tag, "target-language")?;
                    if let Some(files) = &mut files {
                        let name = reader.attribute(&tag, "original")?;
                        files.names.push(name.unwrap_or_default());
                    }
                }
                (b"trans-unit", _) => {
                    let id = reader.attribute(&tag, "id")?.ok_or(ReadError::MissingId)?;
                    current = Some((id, TranslatedUnit::default()));
                }
                (b"source", Some((_, unit))) => unit.source = reader.fragment()?,
                (b"target", Some((_, unit))) => unit.target = Some(reader.fragment()?),
                (b"seg-source" | b"alt-trans" | b"note" | b"context-group", Some(_)) => {
                    reader.skip()?
                }
                _ => {}
            },
            Event::End(tag) if tag.local_name().as_ref() == b"trans-unit" => {
                let Some((id, unit)) = current.take() else {
                    continue;
                };
                let known = files.as_mut().and_then(|files| {
                    let file = files.names.len() - 1;
                    let known = files.of_units.insert(id.clone(), file)?;
                    Some((&mut files.repeated, known, file))
                });
                let Some((repeated, known, file)) = known else {
                    if translations.units.insert(id.clone(), unit).is_some() {
                        return Err(ReadError::DuplicateId(id));
                    }
                    continue;
                };
                if let Some(first) = translations.units.remove(&id) {
                    let units = repeated.entry(known).or_default();
                    units.insert(id.clone(), first);
                }
                let units = repeated.entry(file).or_default();
                if units.insert(id.clone(), unit).is_some() {
                    return Err(ReadError::DuplicateId(id));
                }
            }
            Event::Eof if reader.depth == 0 => {
                if let Some(files) = files {
                    translations.repeated = files.into_repeated()?;
                }
                return Ok(translations);
            }
            Event::Eof => return Err(ReadError::UnexpectedEnd),
            _ => {}
        }
    }
}

struct UnitReader<'x> {
    xml: Reader<&'x [u8]>,
    /// The number of open elements.
    depth: usize,
}

impl<'x> UnitReader<'x> {
    fn next(&mut self) -> Result<Event<'x>> {
        let event = self.xml.read_event().map_err(|error| self.error(error))?;
        match event {
            Event::Start(_) => self.depth += 1,
            // The parser refuses an end without a start.
            Event::End(_) => self.depth -= 1,
            _ => {}
        }
        Ok(event)
    }

    /// Reads up to the start of the root element.
    fn root(&mut self) -> Result<()> {
        loop {
            match self.next()? {
                Event::Start(tag) if tag.local_name().as_ref() == b"xliff" => {
                    // Version 2 has other elements, so none of its translations would be found.
                    return match self.attribute(&tag, "version")? {
                        Some(version) if !version.trim_start().starts_with('1') => {
                            Err(ReadError::NotXliff)
                        }
                        _ => Ok(()),
                    };
                }
                Event::Start(_) | Event::Eof => return Err(ReadError::NotXliff),
                _ => {}
            }
        }
    }

    fn error(&self, error: impl fmt::Display) -> ReadError {
        ReadError::Xml {
            offset: self.xml.buffer_position(),
            message: error.to_string(),
        }
    }

    fn attribute(&self, tag: &BytesStart<'_>, name: &str) -> Result<Option<String>> {
        let attribute = tag
            .try_get_attribute(name)
            .map_err(|error| self.error(error))?;
        attribute
            .map(|attribute| attribute.normalized_value(XmlVersion::Implicit1_0))
            .transpose()
            .map(|value| value.map(|value| value.into_owned()))
            .map_err(|error| self.error(error))
    }

    /// Appends the character data of `event`, if it is any.
    fn text(&self, event: &Event<'x>, output: &mut String) -> Result<()> {
        match event {
            Event::Text(text) => {
                output.push_str(&text.xml10_content().map_err(|error| self.error(error))?);
            }
            Event::CData(text) => {
                output.push_str(&text.xml10_content().map_err(|error| self.error(error))?);
            }
            Event::GeneralRef(reference) => output.push(self.reference(reference)?),
            _ => {}
        }
        Ok(())
    }

    fn reference(&self, reference: &BytesRef<'_>) -> Result<char> {
        if let Some(c) = reference
            .resolve_char_ref()
            .map_err(|error| self.error(error))?
        {
            return Ok(c);
        }
        let name = reference.decode().map_err(|error| self.error(error))?;
        predefined_entity(&name).ok_or_else(|| ReadError::UnknownEntity(name.into_owned()))
    }

    /// Reads the text up to the end of the current element, nested elements included.
    fn inner_text(&mut self) -> Result<String> {
        let mut output = String::new();
        let mut depth = 0;
        loop {
            match self.next()? {
                Event::Start(_) => depth += 1,
                Event::End(_) if depth == 0 => return Ok(output),
                Event::End(_) => depth -= 1,
                Event::Eof => return Err(ReadError::UnexpectedEnd),
                event => self.text(&event, &mut output)?,
            }
        }
    }

    fn skip(&mut self) -> Result<()> {
        let mut depth = 0;
        loop {
            match self.next()? {
                Event::Start(_) => depth += 1,
                Event::End(_) if depth == 0 => return Ok(()),
                Event::End(_) => depth -= 1,
                Event::Eof => return Err(ReadError::UnexpectedEnd),
                _ => {}
            }
        }
    }

    /// Reads the content of a `<source>` or `<target>`.
    fn fragment(&mut self) -> Result<TextFragment<'static>> {
        let mut text = String::new();
        let mut codes = Vec::new();
        // For each open element, the id of the pair it stands for, if it is a `<g>`.
        let mut open: Vec<Option<u32>> = Vec::new();
        loop {
            let event = self.next()?;
            match &event {
                Event::Start(tag) => {
                    let name = tag.local_name();
                    let kind = match name.as_ref() {
                        b"ph" | b"x" => CodeKind::Placeholder,
                        b"bpt" | b"bx" | b"g" => CodeKind::Open,
                        b"ept" | b"ex" => CodeKind::Close,
                        b"it" => match self.attribute(tag, "pos")?.as_deref() {
                            Some("close") => CodeKind::Close,
                            _ => CodeKind::Open,
                        },
                        _ => {
                            open.push(None);
                            continue;
                        }
                    };
                    // Our ids are numbers. Any other id is foreign, and 0 matches no code.
                    // The two ends of a pair may have ids of their own and share a `rid`.
                    let number = |name| {
                        let value = self.attribute(tag, name)?;
                        Ok(value.and_then(|id| id.parse().ok()))
                    };
                    let shared = match name.as_ref() {
                        b"bpt" | b"ept" | b"bx" | b"ex" => number("rid")?,
                        _ => None,
                    };
                    let id = match shared {
                        Some(id) => id,
                        None => number("id")?.unwrap_or(0),
                    };
                    let data = match name.as_ref() {
                        b"g" => {
                            open.push(Some(id));
                            String::new()
                        }
                        _ => self.inner_text()?,
                    };
                    let paired = kind != CodeKind::Placeholder && name.as_ref() != b"it";
                    codes.push(code(text.len(), id, kind, paired, data));
                }
                Event::End(_) => match open.pop() {
                    None => {
                        return Ok(TextFragment {
                            text: text.into(),
                            codes,
                        });
                    }
                    Some(None) => {}
                    Some(Some(id)) => {
                        codes.push(code(text.len(), id, CodeKind::Close, true, String::new()))
                    }
                },
                Event::Eof => return Err(ReadError::UnexpectedEnd),
                event => self.text(event, &mut text)?,
            }
        }
    }
}

/// The character that an entity of XML itself stands for.
pub(crate) fn predefined_entity(name: &str) -> Option<char> {
    match name {
        "lt" => Some('<'),
        "gt" => Some('>'),
        "amp" => Some('&'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => None,
    }
}

fn code(offset: usize, id: u32, kind: CodeKind, paired: bool, data: String) -> Code<'static> {
    Code {
        id,
        kind,
        paired,
        ..Code::placeholder(offset, "", data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okapi_core::{MergeReport, ResourceId, TextUnit};

    fn unit(body: &str) -> TranslatedUnit {
        let xliff = format!(
            "<xliff><file><body><trans-unit id='tu1'>{body}</trans-unit></body></file></xliff>"
        );
        read(&xliff).unwrap().units.remove("tu1").unwrap()
    }

    #[test]
    fn reads_text_entities_and_cdata() {
        let unit = unit(
            "<source>a</source><target>&lt;b&gt; &amp;&#13;&#x17C;<![CDATA[<i>]]>\r\nz </target>",
        );
        assert_eq!(unit.target.unwrap(), TextFragment::plain("<b> &\rż<i>\nz "));
    }

    #[test]
    fn a_missing_target_differs_from_an_empty_one() {
        assert_eq!(unit("<source>a</source>").target, None);
        assert_eq!(
            unit("<source>a</source><target/>").target,
            Some(TextFragment::default())
        );
    }

    #[test]
    fn reads_codes_and_looks_through_markers() {
        let target = unit(
            "<source/><target><mrk mid='0' mtype='seg'>a<ph id='1'>&lt;br></ph><g id='2'>b</g><x id='3'/></mrk> c</target>",
        )
        .target
        .unwrap();
        assert_eq!(target.text, "ab c");
        let codes: Vec<_> = target
            .codes
            .iter()
            .map(|c| (c.offset, c.id, c.kind, c.data.as_ref()))
            .collect();
        assert_eq!(
            codes,
            [
                (1, 1, CodeKind::Placeholder, "<br>"),
                (1, 2, CodeKind::Open, ""),
                (2, 2, CodeKind::Close, ""),
                (2, 3, CodeKind::Placeholder, ""),
            ]
        );
    }

    #[test]
    fn ignores_segmented_sources_and_alternatives() {
        let unit = unit(
            "<source>a</source><seg-source><mrk>x</mrk></seg-source><target>b</target>\
             <alt-trans><source>c</source><target>d</target></alt-trans>",
        );
        assert_eq!(unit.source.text, "a");
        assert_eq!(unit.target.unwrap().text, "b");
    }

    #[test]
    fn files_can_have_units_with_the_same_id() {
        let file = |name: &str, units: &[(&str, &str)]| {
            let units = units.iter().map(|(id, target)| {
                format!(
                    "<trans-unit id='{id}'><source>x</source><target>{target}</target></trans-unit>"
                )
            });
            format!(
                "<file original='{name}'>{}</file>",
                units.collect::<String>()
            )
        };
        let files = [
            file("a", &[("1", "a1"), ("2", "a2")]),
            file("b", &[("1", "b1"), ("3", "b3")]),
            file("c", &[("1", "c1")]),
        ];
        let translations = read(&format!("<xliff>{}</xliff>", files.concat())).unwrap();
        let mut ids: Vec<_> = translations.units.keys().collect();
        ids.sort();
        assert_eq!(ids, ["2", "3"]);
        let unit = |id: &str| {
            TextUnit::new(
                ResourceId::named(id.to_owned()),
                TextFragment::plain("x"),
                0..0,
            )
        };
        let mut report = MergeReport::default();
        let mut target = |file: &str, id| {
            let unit = unit(id);
            let target = translations.target_in(file, &unit, &mut report);
            target.map(|(target, _)| target.text.into_owned())
        };
        assert_eq!(target("a", "1").as_deref(), Some("a1"));
        assert_eq!(target("b", "1").as_deref(), Some("b1"));
        assert_eq!(target("c", "1").as_deref(), Some("c1"));
        assert_eq!(target("d", "1"), None);
        assert_eq!(target("d", "2").as_deref(), Some("a2"));
    }

    #[test]
    fn broken_files_are_errors() {
        assert!(matches!(
            read("<xliff><trans-unit id='1'><target>x"),
            Err(ReadError::UnexpectedEnd)
        ));
        assert!(matches!(
            read("<xliff><trans-unit/></xliff>"),
            Err(ReadError::MissingId)
        ));
        let twice = "<xliff><trans-unit id='1'/><trans-unit id='1'/></xliff>";
        assert!(matches!(read(twice), Err(ReadError::DuplicateId(_))));
        let files = "<xliff><file original='a'><trans-unit id='1'/></file>\
             <file original='b'><trans-unit id='1'/><trans-unit id='1'/></file></xliff>";
        assert!(matches!(read(files), Err(ReadError::DuplicateId(_))));
        // Two files with the same name.
        let file = |name: &str| {
            let units: String = (1..=9)
                .map(|id| format!("<trans-unit id='{id}'/>"))
                .collect();
            format!("<file original='{name}'>{units}</file>")
        };
        let files = format!("<xliff>{}{}{}</xliff>", file("a"), file("b"), file("a"));
        let error = read(&files).unwrap_err();
        assert_eq!(error, ReadError::DuplicateId("1".to_owned()));
        assert!(matches!(
            read("<xliff><b></xliff>"),
            Err(ReadError::Xml { .. })
        ));
        // Cut off between two units.
        let cut = "<xliff><file><body><trans-unit id='1'/>";
        assert!(matches!(read(cut), Err(ReadError::UnexpectedEnd)));
    }

    #[test]
    fn other_files_are_not_read_as_empty() {
        for other in [
            "",
            "text",
            "{\"a\": \"b\"}",
            "<?xml version='1.0'?><html/>",
            "<xliff version='2.0'><file><unit id='1'/></file></xliff>",
        ] {
            assert_eq!(read(other).unwrap_err(), ReadError::NotXliff, "{other}");
        }
        assert!(read("</xliff>").is_err());
        assert!(read("\n<!-- c --><x:xliff version='1.2' xmlns:x='u'/>").is_ok());
    }

    #[test]
    fn a_nested_element_named_xliff_does_not_end_the_file() {
        let nested = "<my:xliff xmlns:my='u'>x</my:xliff><my:xliff xmlns:my='u'/>";
        let xliff = format!(
            "<xliff version='1.2'><file><header>{nested}</header><body>\
             <trans-unit id='tu1'><source>a</source>{nested}<target>b</target></trans-unit>{nested}\
             <trans-unit id='tu2'><source>c</source><target>d</target></trans-unit>\
             </body></file></xliff><!-- end -->"
        );
        let translations = read(&xliff).unwrap();
        for (id, expected) in [("tu1", "b"), ("tu2", "d")] {
            let target = translations.units[id].target.as_ref().unwrap();
            assert_eq!(target.text, expected);
        }
    }

    #[test]
    fn the_ends_of_a_pair_are_joined_by_rid() {
        for codes in [
            "<bx id=\"7\" rid=\"1\"/>a<ex id=\"8\" rid=\"1\"/>",
            "<bx id=\"1\" rid=\"r1\"/>a<ex id=\"1\" rid=\"r1\"/>",
        ] {
            let xliff = format!(
                "<xliff><trans-unit id=\"tu1\"><source/><target>{codes}</target></trans-unit></xliff>"
            );
            let translations = read(&xliff).unwrap();
            let target = translations.units["tu1"].target.as_ref().unwrap();
            let ids: Vec<_> = target.codes.iter().map(|code| code.id).collect();
            assert_eq!(ids, [1, 1]);
        }
    }
}
