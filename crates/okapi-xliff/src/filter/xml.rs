//! Reading XML with the place of everything in the document.

use std::borrow::Cow;
use std::ops::Range;

use okapi_core::FilterError;
use quick_xml::events::attributes::Attribute;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use super::check::{self, Prolog};
use crate::reader::predefined_entity;
use crate::writer::{Escape, escape};

pub(super) type Result<T> = std::result::Result<T, FilterError>;

/// Something in the document. An empty element has an end as well.
pub(super) enum Node<'x> {
    Start(BytesStart<'x>),
    End,
    Text(Cow<'x, str>),
    /// The end of the document.
    Eof,
}

pub(super) struct Xml<'x> {
    pub input: &'x str,
    reader: Reader<&'x [u8]>,
    /// Where the last node is.
    pub span: Range<usize>,
    /// The number of open elements.
    pub depth: usize,
    /// The prefixes that are declared, with the number of elements their element is in.
    namespaces: Vec<(usize, Cow<'x, str>, Cow<'x, str>)>,
    /// A node that comes again.
    unread: Option<Node<'x>>,
    prolog: Prolog,
}

impl<'x> Xml<'x> {
    pub fn new(input: &'x str) -> Self {
        let mut reader = Reader::from_str(input);
        reader.config_mut().expand_empty_elements = true;
        reader.config_mut().check_comments = true;
        Self {
            input,
            reader,
            span: 0..0,
            depth: 0,
            namespaces: Vec::new(),
            unread: None,
            prolog: Prolog::default(),
        }
    }

    pub fn error(&self, message: impl Into<String>) -> FilterError {
        FilterError::syntax_at(self.input, self.span.start, message)
    }

    /// The next node, without comments and processing instructions.
    pub fn next(&mut self) -> Result<Node<'x>> {
        if let Some(node) = self.unread.take() {
            return Ok(node);
        }
        loop {
            self.span = self.span.end..self.span.end;
            let event = self.reader.read_event();
            let event = event.map_err(|error| self.error(error.to_string()))?;
            self.span.end = self.reader.buffer_position() as usize;
            self.check(&event)?;
            match event {
                Event::Start(tag) => {
                    self.depth += 1;
                    return Ok(Node::Start(tag));
                }
                Event::End(_) => {
                    // The reader refuses an end without a start.
                    self.depth -= 1;
                    let depth = self.depth;
                    while self.namespaces.pop_if(|(of, ..)| *of >= depth).is_some() {}
                    return Ok(Node::End);
                }
                Event::Text(text) => {
                    let text = text.xml10_content();
                    let text = text.map_err(|error| self.error(error.to_string()))?;
                    return Ok(Node::Text(text));
                }
                Event::CData(text) => {
                    let text = text.xml10_content();
                    let text = text.map_err(|error| self.error(error.to_string()))?;
                    return Ok(Node::Text(text));
                }
                Event::GeneralRef(reference) => {
                    let c = reference.resolve_char_ref();
                    let c = match c.map_err(|error| self.error(error.to_string()))? {
                        Some(c) => c,
                        None => {
                            let name = reference.decode();
                            let name = name.map_err(|error| self.error(error.to_string()))?;
                            let c = predefined_entity(&name);
                            c.ok_or_else(|| self.error(format!("unknown entity '&{name};'")))?
                        }
                    };
                    return Ok(Node::Text(Cow::Owned(c.to_string())));
                }
                Event::Eof if self.depth == 0 => return Ok(Node::Eof),
                Event::Eof => return Err(self.error("the document ends too early")),
                _ => {}
            }
        }
    }

    /// Refuses what is not well-formed and the reader lets through.
    fn check(&mut self, event: &Event<'_>) -> Result<()> {
        let source = &self.input[self.span.clone()];
        let is_outside = self.depth == 0;
        let checked = match event {
            Event::Start(tag) => {
                self.declare(tag)?;
                let root = match is_outside {
                    true => self.prolog.root(),
                    false => Ok(()),
                };
                root.and_then(|()| check::start_tag(source, |prefix| self.namespace(prefix)))
            }
            Event::Text(_) if is_outside && !source.chars().all(check::is_space) => {
                Err("text outside the root element")
            }
            Event::Text(_) if source.contains("]]>") => Err("']]>' in a text"),
            Event::CData(_) | Event::GeneralRef(_) if is_outside => {
                Err("text outside the root element")
            }
            Event::Decl(_) => check::declaration(source, self.span.clone()),
            Event::PI(_) => check::instruction(&source[2..source.len() - 2]),
            Event::DocType(_) => self.prolog.doctype(),
            _ => Ok(()),
        };
        checked.map_err(|message| self.error(message))
    }

    /// Lets the last node come again.
    pub fn unread(&mut self, node: Node<'x>) {
        self.unread = Some(node);
    }

    /// Goes to the end of the element that began last.
    pub fn skip(&mut self) -> Result<()> {
        let outside = self.depth - 1;
        while self.depth > outside {
            self.next()?;
        }
        Ok(())
    }

    /// The text up to the end of the element that began last, with that of the elements in it.
    pub fn text(&mut self) -> Result<Cow<'x, str>> {
        let outside = self.depth - 1;
        let mut text = Cow::Borrowed("");
        while self.depth > outside {
            if let Node::Text(next) = self.next()? {
                push(&mut text, next);
            }
        }
        Ok(text)
    }

    fn declare(&mut self, tag: &BytesStart<'_>) -> Result<()> {
        let raw: &[u8] = tag;
        if !raw.windows(5).any(|bytes| bytes == b"xmlns") {
            return Ok(());
        }
        for attribute in tag.attributes().with_checks(false) {
            let attribute = attribute.map_err(|error| self.error(error.to_string()))?;
            let prefix = match attribute.key.as_ref() {
                b"xmlns" => &[],
                key => match key.strip_prefix(b"xmlns:") {
                    Some(prefix) => prefix,
                    None => continue,
                },
            };
            let prefix = String::from_utf8_lossy(prefix).into_owned();
            let name = self.value(&attribute)?;
            self.namespaces.push((self.depth, prefix.into(), name));
        }
        Ok(())
    }

    /// The namespace that a prefix stands for. That of names without one is under "".
    pub fn namespace(&self, prefix: &str) -> Option<&str> {
        let mut known = self.namespaces.iter().rev();
        let found = known.find(|(_, known, _)| known == prefix);
        found.map(|(.., name)| name.as_ref())
    }

    /// The namespace of an element.
    pub fn namespace_of(&self, tag: &BytesStart<'_>) -> Option<&str> {
        let prefix = tag.name().prefix();
        let prefix = prefix.map(|prefix| String::from_utf8_lossy(prefix.into_inner()).into_owned());
        self.namespace(prefix.as_deref().unwrap_or_default())
    }

    /// Calls `each` with the name and the value of every attribute, in order, until it returns
    /// false.
    pub fn attributes(
        &self,
        tag: &BytesStart<'_>,
        mut each: impl FnMut(&str, Cow<'x, str>) -> bool,
    ) -> Result<()> {
        for attribute in tag.attributes().with_checks(false) {
            let attribute = attribute.map_err(|error| self.error(error.to_string()))?;
            let name = str::from_utf8(attribute.key.into_inner());
            let name = name.map_err(|error| self.error(error.to_string()))?;
            if !each(name, self.value(&attribute)?) {
                break;
            }
        }
        Ok(())
    }

    fn value(&self, attribute: &Attribute<'_>) -> Result<Cow<'x, str>> {
        let value = attribute.normalized_value(XmlVersion::Implicit1_0);
        let value = value.map_err(|error| self.error(error.to_string()))?;
        let part = match &value {
            Cow::Borrowed(value) => self.part(value),
            Cow::Owned(_) => None,
        };
        Ok(part.map_or_else(|| Cow::Owned(value.into_owned()), Cow::Borrowed))
    }

    /// The same text as a part of the document, if it is one.
    fn part(&self, text: &str) -> Option<&'x str> {
        let start = text
            .as_ptr()
            .addr()
            .checked_sub(self.input.as_ptr().addr())?;
        self.input.get(start..start + text.len())
    }

    /// The value of the attribute `name` of a namespace.
    pub fn attribute_of(
        &self,
        tag: &BytesStart<'_>,
        namespace: &str,
        name: &str,
    ) -> Result<Option<Cow<'x, str>>> {
        let mut found = None;
        self.attributes(tag, |full, value| {
            if let Some((prefix, local)) = full.split_once(':')
                && local == name
                && self
                    .namespace(prefix)
                    .is_some_and(|known| known.starts_with(namespace))
            {
                found = Some(value);
            }
            found.is_none()
        })?;
        Ok(found)
    }

    /// Whether an attribute says something about the text in a `<mrk>`.
    fn is_metadata(&self, name: &str) -> bool {
        const NAMESPACES: [&str; 2] = [
            "http://www.w3.org/2005/11/its",
            "http://www.w3.org/ns/its-xliff/",
        ];
        let prefix = name.split_once(':').map(|(prefix, _)| prefix);
        let namespace = prefix.and_then(|prefix| self.namespace(prefix));
        matches!(name, "comment" | "xml:lang")
            || namespace.is_some_and(|name| NAMESPACES.contains(&name))
    }

    /// The start tag as Okapi writes it in the data of a code.
    pub fn start_tag(&self, tag: &BytesStart<'_>) -> Result<String> {
        let mut output = format!("<{}", String::from_utf8_lossy(tag.name().into_inner()));
        let is_mark = tag.name().as_ref() == b"mrk";
        let mut write = |only_namespaces: bool| {
            self.attributes(tag, |name, value| {
                let is_namespace = name == "xmlns" || name.starts_with("xmlns:");
                if is_namespace == only_namespaces && !(is_mark && self.is_metadata(name)) {
                    output.push(' ');
                    output.push_str(name);
                    output.push_str("=\"");
                    escape(&mut output, &value, Escape::Attribute);
                    output.push('"');
                }
                true
            })
        };
        write(true)?;
        write(false)?;
        output.push('>');
        Ok(output)
    }
}

/// The name of an element without its prefix.
pub(super) fn local_name<'t>(tag: &'t BytesStart<'_>) -> &'t [u8] {
    tag.local_name().into_inner()
}

/// Appends to a text that can be a part of the document as long as there is only one.
pub(super) fn push<'x>(text: &mut Cow<'x, str>, next: Cow<'x, str>) {
    match text.is_empty() {
        true => *text = next,
        false => text.to_mut().push_str(&next),
    }
}
