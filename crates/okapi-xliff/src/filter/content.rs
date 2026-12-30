//! Reads the content of a `<source>` or `<target>`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use okapi_core::CodeKind;
use quick_xml::events::BytesStart;

use super::sdl::TagDefinitions;
use super::text::{Code, Container, Fragment};
use super::write::optional;
use super::xml::{Node, Result, Xml, local_name, push};
use crate::writer::attribute;

/// The type of `<bpt>`, `<bx/>` and their partners if they do not name one.
const PAIRED_TYPE: &str = "Xpt";

/// Up to how many codes a text can have for its pairs to be looked for each time a `<g>` or a
/// `<mrk>` ends.
/// Okapi always does that. The result depends on it if other tags have no partner.
const MAX_CODES_OF_PARTS: usize = 100;

/// An open element.
enum Open<'x> {
    Group {
        id: i32,
        original_id: Option<Cow<'x, str>>,
        code_type: Cow<'x, str>,
        start: usize,
    },
    Segment {
        id: Option<Cow<'x, str>>,
        start: Range<usize>,
    },
    Mark {
        id: i32,
        start: usize,
        /// See [`Code::mark`].
        written: Option<Rc<str>>,
    },
    /// One that is left out, without what it contains.
    Other,
}

/// What an inline element says about itself.
#[derive(Default)]
struct Attributes<'x> {
    id: Option<Cow<'x, str>>,
    /// The id of a `<mrk>`.
    mid: Option<Cow<'x, str>>,
    /// The type of a `<mrk>`.
    mark_type: Option<Cow<'x, str>>,
    language: Option<Cow<'x, str>>,
    space: Option<Cow<'x, str>>,
    comment: Option<Cow<'x, str>>,
    /// Joins the two tags of a pair.
    rid: Option<Cow<'x, str>>,
    code_type: Option<Cow<'x, str>>,
    position: Option<Cow<'x, str>>,
}

impl Attributes<'_> {
    /// What the XLIFF has for a `<mrk>`, if that says something about its text.
    fn mark(&self) -> Option<Rc<str>> {
        let mut mark = String::from("mrk");
        optional(&mut mark, "xml:lang", self.language.as_deref());
        let space = self.space.as_deref();
        let space = space.filter(|space| matches!(*space, "preserve" | "default"));
        optional(&mut mark, "xml:space", space);
        optional(&mut mark, "comment", self.comment.as_deref());
        let mark_type = match self.mark_type.as_deref() {
            None if mark == "mrk" => return None,
            None => "x-its".into(),
            Some(own) if own == "term" || own.starts_with("x-") => Cow::Borrowed(own),
            Some(own) => Cow::Owned(format!("x-{own}")),
        };
        attribute(&mut mark, "mtype", &mark_type);
        Some(mark.into())
    }
}

/// The type of the codes for a `<mrk>`.
fn type_of_mark(mark: Option<&Rc<str>>) -> Option<Cow<'static, str>> {
    Some(mark.map_or("mrk", |_| "_annotation_").into())
}

pub(super) struct ContentReader<'r, 'x> {
    pub xml: &'r mut Xml<'x>,
    pub definitions: Option<&'r TagDefinitions<'x>>,
    /// The number for the next code that the document does not have as such. They go down.
    pub extra_id: &'r mut i32,
    /// Whether a `<mrk>` was there.
    pub has_marks: bool,
    /// Whether each code keeps the id that it has, whatever its partner has.
    pub keeps_ids: bool,
}

impl<'x> ContentReader<'_, 'x> {
    /// Reads up to the end of the element that began last.
    pub fn read(&mut self) -> Result<Container<'x>> {
        let mut content = Container::default();
        let mut current = Fragment::unbalanced();
        let mut open: Vec<Open<'x>> = Vec::new();
        let mut types = Types::default();
        // The last id, for an element without one, and the last one a mark without one got.
        let (mut id, mut mark_id) = (0_i32, -1);
        loop {
            match self.xml.next()? {
                Node::Text(text) => self.push_text(&mut current, &text, true)?,
                Node::Start(tag) => {
                    let name = local_name(&tag);
                    let start = self.xml.span.start;
                    let attributes = self.attributes(&tag)?;
                    let mark_type = attributes.mark_type.as_deref();
                    match (name, mark_type) {
                        (b"mrk", Some("seg")) => {
                            self.has_marks = true;
                            content
                                .push_text(std::mem::replace(&mut current, Fragment::unbalanced()));
                            id = id.wrapping_add(1);
                            if integer(attributes.mid.as_deref()).is_none() {
                                mark_id -= 1;
                            }
                            open.push(Open::Segment {
                                id: attributes.mid,
                                start: self.xml.span.clone(),
                            });
                        }
                        (b"mrk", Some("x-sdl-comment")) => open.push(Open::Other),
                        (b"mrk", _) => {
                            self.has_marks = true;
                            let mark = integer(attributes.mid.as_deref()).unwrap_or_else(|| {
                                mark_id -= 1;
                                mark_id
                            });
                            if mark_type == Some("protected") {
                                let mut code =
                                    Code::new(CodeKind::Placeholder, mark, Some("mrk".into()));
                                code.original_id = attributes.mid;
                                self.element(&mut current, code, false)?;
                                continue;
                            }
                            let written = attributes.mark();
                            let code_type = type_of_mark(written.as_ref());
                            let mut code = Code::new(CodeKind::Open, mark, code_type);
                            code.mark = written.clone();
                            code.opens = Some(start);
                            code.span = self.xml.span.clone();
                            self.push(&mut current, code)?;
                            open.push(Open::Mark {
                                id: mark,
                                start,
                                written,
                            });
                        }
                        (b"g", _) => {
                            id = integer(attributes.id.as_deref()).unwrap_or(id.wrapping_add(1));
                            let code_type = attributes.code_type.unwrap_or("g".into());
                            let mut code = Code::new(CodeKind::Open, id, Some(code_type));
                            code.original_id = attributes.id.clone();
                            code.opens = Some(start);
                            code.span = self.xml.span.clone();
                            self.define(&mut code, attributes.id.as_deref());
                            let code_type = code.code_type.clone();
                            self.push(&mut current, code)?;
                            open.push(Open::Group {
                                id,
                                original_id: attributes.id,
                                code_type,
                                start,
                            });
                        }
                        (b"x" | b"ph" | b"it" | b"bx" | b"ex" | b"bpt" | b"ept", _) => {
                            let is_closing = matches!(name, b"ex" | b"ept");
                            id = integer(attributes.id.as_deref()).unwrap_or(match is_closing {
                                true => -1,
                                false => id.wrapping_add(1),
                            });
                            let kind = match name {
                                b"bx" | b"bpt" => CodeKind::Open,
                                b"ex" | b"ept" => CodeKind::Close,
                                b"it" => match attributes.position.as_deref() {
                                    Some("open" | "begin") => CodeKind::Open,
                                    Some("close" | "end") => CodeKind::Close,
                                    _ => CodeKind::Placeholder,
                                },
                                _ => CodeKind::Placeholder,
                            };
                            let code_type = match name {
                                b"x" => Some(attributes.code_type.clone().unwrap_or("x".into())),
                                b"bx" | b"bpt" => Some(types.store(&attributes)),
                                b"ex" | b"ept" => Some(types.find(&attributes)),
                                _ => attributes.code_type,
                            };
                            let mut code = Code::new(kind, id, code_type);
                            code.original_id = attributes.id.clone();
                            let is_defined = matches!(name, b"x" | b"ph" | b"it");
                            self.element(&mut current, code, is_defined)?;
                            if self.keeps_ids
                                && let Some(code) = current.codes.last_mut()
                            {
                                code.original_id = attributes.id;
                            }
                        }
                        _ => open.push(Open::Other),
                    }
                }
                Node::End => match open.pop() {
                    None => {
                        if !current.is_empty() {
                            content.push_text(current);
                            content.match_ids();
                        }
                        return Ok(content);
                    }
                    Some(Open::Other) => {}
                    Some(Open::Segment { id, start }) => {
                        content.push_segment(
                            std::mem::replace(&mut current, Fragment::unbalanced()),
                            id,
                            start,
                            self.xml.span.end,
                        );
                    }
                    Some(Open::Mark {
                        id: mark,
                        start,
                        written,
                    }) => {
                        id = mark;
                        let code_type = type_of_mark(written.as_ref());
                        let mut code = Code::new(CodeKind::Close, id, code_type);
                        code.mark = written;
                        code.closes = Some(start);
                        code.span = self.xml.span.clone();
                        let is_written = code.mark.is_some();
                        self.push(&mut current, code)?;
                        current.is_unbalanced = true;
                        if is_written && current.codes.len() <= MAX_CODES_OF_PARTS {
                            current.balance();
                        }
                    }
                    Some(Open::Group {
                        id: group,
                        original_id,
                        code_type,
                        start,
                    }) => {
                        id = group;
                        let is_opening =
                            |code: &&Code<'_>| code.kind == CodeKind::Open && code.id == group;
                        let opening = current.codes.iter().find(is_opening);
                        let known_type = opening.map(|code| code.code_type.clone());
                        if known_type.is_some() && current.codes.len() <= MAX_CODES_OF_PARTS {
                            current.balance();
                        }
                        let code_type = known_type.unwrap_or(code_type);
                        let mut code = Code::new(CodeKind::Close, group, Some(code_type));
                        code.closes = Some(start);
                        code.span = self.xml.span.clone();
                        self.define(&mut code, original_id.as_deref());
                        code.original_id = original_id;
                        self.push(&mut current, code)?;
                        current.is_unbalanced = true;
                    }
                },
                // The reader fails before that.
                Node::Eof => return Ok(content),
            }
        }
    }

    fn attributes(&self, tag: &BytesStart<'x>) -> Result<Attributes<'x>> {
        let mut attributes = Attributes::default();
        self.xml.attributes(tag, |name, value| {
            let place = match name {
                "id" => &mut attributes.id,
                "mid" => &mut attributes.mid,
                "mtype" => &mut attributes.mark_type,
                "xml:lang" => &mut attributes.language,
                "xml:space" => &mut attributes.space,
                "comment" => &mut attributes.comment,
                "rid" => &mut attributes.rid,
                "ctype" => &mut attributes.code_type,
                "pos" => &mut attributes.position,
                _ => return true,
            };
            *place = Some(value);
            true
        })?;
        Ok(attributes)
    }

    fn push(&self, fragment: &mut Fragment<'x>, code: Code<'x>) -> Result<()> {
        fragment.push(code).map_err(|error| self.xml.error(error))
    }

    /// Appends characters. Okapi has a meaning of its own for some, so they become codes.
    fn push_text(
        &mut self,
        fragment: &mut Fragment<'x>,
        text: &str,
        is_numbered: bool,
    ) -> Result<()> {
        let mut rest = text;
        while rest.as_bytes().contains(&0xEE)
            && let Some(at) = rest.find(|c| matches!(c, '\u{E101}'..='\u{E103}'))
        {
            let (before, marker) = rest.split_at(at);
            let (marker, after) = marker.split_at('\u{E101}'.len_utf8());
            fragment.text.push_str(before);
            let id = match is_numbered {
                true => std::mem::replace(self.extra_id, self.extra_id.wrapping_sub(1)),
                false => -1,
            };
            let mut code = Code::new(CodeKind::Placeholder, id, None);
            code.data = marker.to_owned().into();
            self.push(fragment, code)?;
            rest = after;
        }
        fragment.text.push_str(rest);
        Ok(())
    }

    fn next_extra_id(&mut self) -> i32 {
        *self.extra_id = self.extra_id.wrapping_sub(1);
        *self.extra_id
    }

    /// Appends the element that began last as `code`, whose data it is. The text in a `<sub>`
    /// is a part of the text, so there are more codes then. `is_defined` says whether the
    /// definitions of tags can have it.
    pub fn element(
        &mut self,
        fragment: &mut Fragment<'x>,
        mut code: Code<'x>,
        is_defined: bool,
    ) -> Result<()> {
        let outside = self.xml.depth - 1;
        let mut start = self.xml.span.start;
        let mut data = Cow::Borrowed("");
        let mut has_sub = false;
        // The names of the elements in it.
        let mut open = Vec::new();
        loop {
            match self.xml.next()? {
                Node::Text(text) => push(&mut data, text),
                Node::Start(tag) if local_name(&tag) == b"sub" => {
                    let sub = self.xml.span.start;
                    let first = Code {
                        data: std::mem::take(&mut data),
                        span: start..self.xml.span.end,
                        opens: Some(sub),
                        original_id: None,
                        ..code.clone()
                    };
                    self.push(fragment, first)?;
                    self.sub(fragment)?;
                    start = self.xml.span.start;
                    code.closes = Some(sub);
                    has_sub = true;
                }
                Node::Start(tag) => {
                    push(&mut data, self.xml.start_tag(&tag)?.into());
                    let name = String::from_utf8_lossy(tag.name().into_inner());
                    open.push(format!("</{name}>"));
                }
                Node::End if self.xml.depth == outside => break,
                Node::End => push(&mut data, open.pop().unwrap_or_default().into()),
                Node::Eof => break,
            }
        }
        code.data = data;
        code.span = start..self.xml.span.end;
        let original_id = code.original_id.take();
        if is_defined {
            self.define(&mut code, original_id.as_deref());
        }
        match has_sub {
            true => code.id = self.next_extra_id(),
            false => code.original_id = original_id,
        }
        self.push(fragment, code)
    }

    /// Reads a `<sub>`. The elements in it become codes with their text, and what is in those
    /// is a `<sub>` again.
    fn sub(&mut self, fragment: &mut Fragment<'x>) -> Result<()> {
        struct Inner<'x> {
            start: usize,
            data: Cow<'x, str>,
            /// Where the `<sub>` before this part of it begins.
            closes: Option<usize>,
        }
        let code = |id, inner: Inner<'x>, end| Code {
            data: inner.data,
            span: inner.start..end,
            closes: inner.closes,
            ..Code::new(CodeKind::Placeholder, id, Some("x-ph".into()))
        };
        let outside = self.xml.depth - 1;
        // The elements around the innermost text.
        let mut around = Vec::new();
        let mut inner: Option<Inner<'x>> = None;
        while self.xml.depth > outside {
            let node = self.xml.next()?;
            let span = self.xml.span.clone();
            match (node, inner.take()) {
                (Node::Text(text), None) => self.push_text(fragment, &text, false)?,
                (Node::Text(text), Some(mut element)) => {
                    push(&mut element.data, text);
                    inner = Some(element);
                }
                (Node::Start(_), None) => {
                    inner = Some(Inner {
                        start: span.start,
                        data: "".into(),
                        closes: None,
                    });
                }
                (Node::Start(_), Some(element)) => {
                    let id = self.next_extra_id();
                    let mut code = code(id, element, span.end);
                    code.opens = Some(span.start);
                    self.push(fragment, code)?;
                    self.next_extra_id();
                    around.push(span.start);
                }
                (Node::End, Some(element)) => {
                    let id = self.next_extra_id();
                    self.push(fragment, code(id, element, span.end))?;
                }
                (Node::End, None) => {
                    inner = around.pop().map(|sub| Inner {
                        start: span.start,
                        data: "".into(),
                        closes: Some(sub),
                    });
                }
                (Node::Eof, _) => break,
            }
        }
        Ok(())
    }

    /// Takes the data from the definitions of the tags, if the document has them.
    fn define(&self, code: &mut Code<'x>, id: Option<&str>) {
        if let (Some(definitions), Some(id)) = (self.definitions, id) {
            definitions.apply(code, id);
        }
    }
}

/// The number that an id stands for. There is none without an id.
fn integer(id: Option<&str>) -> Option<i32> {
    let id = id.filter(|id| !id.is_empty())?;
    if let Ok(number) = id.parse() {
        return Some(number);
    }
    let hash = id.encode_utf16().fold(0i32, |hash, unit| {
        hash.wrapping_mul(31).wrapping_add(i32::from(unit))
    });
    Some(if hash > 0 { -hash } else { hash })
}

/// The types of the opening codes so far, as closing ones have none.
#[derive(Default)]
struct Types<'x> {
    by_rid: HashMap<Cow<'x, str>, Cow<'x, str>>,
    by_id: HashMap<Cow<'x, str>, Cow<'x, str>>,
}

impl<'x> Types<'x> {
    fn store(&mut self, attributes: &Attributes<'x>) -> Cow<'x, str> {
        let own = attributes.code_type.clone();
        let own = own.filter(|own| !own.trim().is_empty());
        let code_type = own.unwrap_or(PAIRED_TYPE.into());
        if let Some(rid) = &attributes.rid {
            self.by_rid.insert(rid.clone(), code_type.clone());
        }
        if let Some(id) = &attributes.id {
            self.by_id.insert(id.clone(), code_type.clone());
        }
        code_type
    }

    fn find(&self, attributes: &Attributes<'x>) -> Cow<'x, str> {
        let of =
            |known: &HashMap<_, Cow<'x, str>>, id: &Option<_>| known.get(id.as_ref()?).cloned();
        let by_rid = of(&self.by_rid, &attributes.rid);
        let found = by_rid.or_else(|| of(&self.by_id, &attributes.id));
        found.unwrap_or(PAIRED_TYPE.into())
    }
}
