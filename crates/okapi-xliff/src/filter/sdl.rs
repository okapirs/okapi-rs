//! What an SDLXLIFF file says in addition.

use std::borrow::Cow;
use std::collections::HashMap;

use okapi_core::CodeKind;

use super::content::ContentReader;
use super::text::{Code, Fragment};
use super::xml::{Node, Result, Xml, local_name};

pub(super) const NAMESPACE: &str = "http://sdl.com/FileTypes/SdlXliff/1.0";

/// The markup that the tags of the texts stand for.
#[derive(Default)]
pub(super) struct TagDefinitions<'x> {
    tags: HashMap<Cow<'x, str>, Definition<'x>>,
}

#[derive(Default)]
struct Definition<'x> {
    name: Option<Cow<'x, str>>,
    open: Option<Cow<'x, str>>,
    close: Option<Cow<'x, str>>,
    placeholder: Option<Cow<'x, str>>,
    isolated: Option<Cow<'x, str>>,
    structural: Option<Cow<'x, str>>,
}

impl<'x> TagDefinitions<'x> {
    /// Reads the `<sdl:tag-defs>` that began last.
    pub fn read(xml: &mut Xml<'x>) -> Result<Self> {
        let outside = xml.depth - 1;
        let mut definitions = Self::default();
        let mut current: Option<(usize, Cow<'x, str>, Definition<'x>)> = None;
        while xml.depth > outside {
            match xml.next()? {
                Node::Start(tag) => {
                    let (mut id, mut name) = (None, None);
                    xml.attributes(&tag, |attribute, value| {
                        match attribute {
                            "id" => id = Some(value),
                            "name" => name = Some(value),
                            _ => {}
                        }
                        true
                    })?;
                    let element = local_name(&tag);
                    let Some((.., definition)) = &mut current else {
                        if element == b"tag" {
                            let id = id.unwrap_or_default();
                            current = Some((xml.depth - 1, id, Definition::default()));
                        }
                        continue;
                    };
                    let place = match element {
                        b"bpt" => &mut definition.open,
                        b"ept" => &mut definition.close,
                        b"ph" => &mut definition.placeholder,
                        b"it" => &mut definition.isolated,
                        b"st" => &mut definition.structural,
                        _ => continue,
                    };
                    definition.name = name;
                    *place = Some(data(xml)?);
                }
                Node::End => {
                    if let Some((_, id, definition)) = current.take_if(|(at, ..)| *at == xml.depth)
                    {
                        definitions.tags.insert(id, definition);
                    }
                }
                _ => {}
            }
        }
        Ok(definitions)
    }

    /// Changes `code` to what the tag with this id is.
    pub fn apply(&self, code: &mut Code<'x>, id: &str) {
        let Some(tag) = self.tags.get(id) else {
            return;
        };
        // The two tags of an element have the same type.
        let code_type = || Cow::Owned(format!("x-sdl:{id}"));
        match code.kind {
            CodeKind::Open => {
                if let Some(data) = &tag.open {
                    code.data = data.clone();
                    code.code_type = code_type();
                }
            }
            CodeKind::Close => match (&tag.close, &tag.name) {
                (Some(data), _) => {
                    code.data = data.clone();
                    code.code_type = code_type();
                }
                (None, Some(name)) if !name.is_empty() => code.code_type = name.clone(),
                _ => {}
            },
            CodeKind::Placeholder => {
                let data = tag.placeholder.as_ref().or(tag.isolated.as_ref());
                if let Some(data) = data.or(tag.structural.as_ref()) {
                    code.data = data.clone();
                    code.code_type = code_type();
                }
            }
        }
    }
}

/// The text of the element that began last, with that in every `<sub>`.
fn data<'x>(xml: &mut Xml<'x>) -> Result<Cow<'x, str>> {
    let mut fragment = Fragment::default();
    let mut reader = ContentReader {
        xml,
        definitions: None,
        extra_id: &mut 0,
        has_marks: false,
        keeps_ids: false,
    };
    let code = Code::new(CodeKind::Placeholder, 0, None);
    reader.element(&mut fragment, code, false)?;
    if let [_] = fragment.codes.as_slice() {
        return Ok(fragment.codes.remove(0).data);
    }
    let mut data = String::new();
    fragment.write_with_data(&mut data);
    Ok(data.into())
}
