//! The XML of a part as a list of tokens, so that a parser can go back to earlier ones.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use quick_xml::escape::unescape;
use quick_xml::events::Event;
use quick_xml::events::attributes::{Attribute as XmlAttribute, Attributes};
use quick_xml::{Reader, XmlVersion};

use crate::symbols::{Namespace, Symbols};
use crate::xml::XmlError;

type Result<T> = std::result::Result<T, XmlError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Start,
    End,
    Text,
    /// Text in a CDATA section.
    Verbatim,
    /// A comment or an instruction.
    Other,
}

#[derive(Debug, Clone, Copy)]
struct Token {
    kind: Kind,
    /// Of the element, for starts and ends.
    namespace: Namespace,
    /// The number of the element whose declarations of namespaces apply.
    scope: u32,
    start: u32,
    end: u32,
    /// The length of the whole name, and of the prefix with its colon.
    name: u16,
    prefix: u16,
    /// The token at the other end of the element.
    partner: u32,
}

/// The tokens of a part. An empty element has a start and an end like any other.
#[derive(Debug)]
pub(crate) struct Tokens<'t> {
    text: &'t str,
    list: Vec<Token>,
    /// What each prefix means from a token on, in order. It means nothing before the first.
    prefixes: HashMap<&'t str, Vec<(u32, Option<Namespace>)>>,
    /// The elements that declare namespaces, by their numbers. The first is for the part.
    scopes: Vec<Scope>,
}

#[derive(Debug)]
struct Scope {
    /// The first token of the element.
    start: u32,
    /// The number of the one around it.
    outside: u32,
    /// Whether a prefix has another meaning outside.
    is_different: bool,
}

/// An element whose end is still to come.
struct OpenElement<'t> {
    token: usize,
    /// The prefixes it declares, with what they mean outside of it.
    declared: Vec<(&'t str, Option<Namespace>)>,
}

/// More attributes than this are an error, as in the parser of Okapi. To look for one that
/// is there twice takes long in a tag with very many.
const MAX_ATTRIBUTES: usize = 1000;

/// An attribute that is not the declaration of a namespace.
pub(crate) struct Attribute<'t> {
    pub namespace: Namespace,
    pub prefix: &'t str,
    pub local: &'t str,
    pub value: Cow<'t, str>,
    /// Where the value is in the text of the part, without the quotes.
    pub span: Range<usize>,
}

fn message(error: impl ToString) -> String {
    error.to_string()
}

impl<'t> Tokens<'t> {
    pub fn new(text: &'t str, symbols: &mut Symbols) -> Result<Self> {
        // Office documents have a tag for every 30 bytes or so.
        let mut tokens = Self::empty(text, text.len() / 30);
        tokens.read(0, false, symbols)?;
        Ok(tokens)
    }

    /// Reads only the element that starts at a byte of `text`. `prefixes` are those that the
    /// elements around it declare.
    pub fn of_element(
        text: &'t str,
        start: usize,
        prefixes: &[(&'t str, Namespace)],
        symbols: &mut Symbols,
    ) -> Result<Self> {
        let mut tokens = Self::empty(text, 8);
        let prefixes = prefixes.iter();
        let prefixes = prefixes.map(|&(prefix, meaning)| (prefix, vec![(0, Some(meaning))]));
        tokens.prefixes.extend(prefixes);
        tokens.read(start, true, symbols)?;
        Ok(tokens)
    }

    /// The prefixes that the outermost element declares.
    pub fn prefixes_of_root(
        text: &'t str,
        symbols: &mut Symbols,
    ) -> Result<Vec<(&'t str, Namespace)>> {
        let mut reader = Reader::from_str(text);
        let mut tokens = Self::empty(text, 0);
        loop {
            let start = reader.buffer_position() as usize;
            let event = reader.read_event();
            let end = reader.buffer_position() as usize;
            let fail = |message| (end.min(text.len()), message);
            match event.map_err(|error| fail(message(error)))? {
                Event::Start(tag) | Event::Empty(tag) => {
                    let name = tag.name().0.len();
                    let declared = tokens.declare(&text[start + 1..end - 1], name, symbols);
                    let declared = declared.map_err(fail)?.into_iter();
                    let meaning = |prefix| Some((prefix, tokens.meaning(0, prefix)?));
                    return Ok(declared.filter_map(|(prefix, _)| meaning(prefix)).collect());
                }
                Event::Eof => return Err(fail("the document has no element".to_owned())),
                _ => {}
            }
        }
    }

    fn empty(text: &'t str, capacity: usize) -> Self {
        Self {
            text,
            list: Vec::with_capacity(capacity),
            prefixes: HashMap::from([("xml", vec![(0, Some(Namespace::XML))])]),
            scopes: vec![Scope {
                start: u32::MAX,
                outside: 0,
                is_different: false,
            }],
        }
    }

    /// Adds the tokens from a byte on: to the end of the element there, or of the text.
    fn read(&mut self, from: usize, is_element: bool, symbols: &mut Symbols) -> Result<()> {
        let tokens = self;
        let text = tokens.text;
        let mut reader = Reader::from_str(&text[from..]);
        let mut open: Vec<OpenElement<'t>> = Vec::new();
        loop {
            if is_element && open.is_empty() && !tokens.list.is_empty() {
                return Ok(());
            }
            let start = from + reader.buffer_position() as usize;
            let event = reader.read_event();
            let end = from + reader.buffer_position() as usize;
            let fail = |message| (end.min(text.len()), message);
            let event = event.map_err(|error| fail(message(error)))?;
            let mut token = Token {
                kind: Kind::Other,
                namespace: Namespace::NONE,
                scope: open
                    .last()
                    .map_or(0, |outer| tokens.list[outer.token].scope),
                start: start as u32,
                end: end as u32,
                name: 0,
                prefix: 0,
                partner: 0,
            };
            let is_empty = matches!(event, Event::Empty(_));
            match event {
                Event::Start(tag) | Event::Empty(tag) => {
                    let name = tag.name().0.len();
                    if tag.name().0.contains(&b'/') {
                        return Err(fail("a name has a slash".to_owned()));
                    }
                    let mut declared = Vec::new();
                    if tag.windows(5).any(|bytes| bytes == b"xmlns") {
                        let tag = &text[start + 1..end - 1];
                        declared = tokens.declare(tag, name, symbols).map_err(fail)?;
                        if !declared.is_empty() {
                            let outside = token.scope;
                            token.scope = tokens.scopes.len() as u32;
                            tokens.scopes.push(Scope {
                                start: tokens.list.len() as u32,
                                outside,
                                is_different: declared.iter().any(|(prefix, meaning)| {
                                    prefix.is_empty() || meaning.is_some()
                                }),
                            });
                        }
                    }
                    token.kind = Kind::Start;
                    token.name = name
                        .try_into()
                        .map_err(|_| fail("a name is too long".to_owned()))?;
                    let name = &text[start + 1..start + 1 + name];
                    let (prefix, _) = split(name);
                    token.prefix = (name.len() - split(name).1.len()) as u16;
                    token.namespace = tokens
                        .meaning(tokens.list.len(), prefix)
                        .ok_or_else(|| fail(format!("the prefix of <{name}> is unknown")))?;
                    open.push(OpenElement {
                        token: tokens.list.len(),
                        declared,
                    });
                    tokens.list.push(token);
                    // Otherwise only a merge would find what is wrong with them.
                    let token = tokens.list.len() - 1;
                    if !tokens.has_plain_attributes(token) {
                        let mut attributes = tokens.attributes(token);
                        attributes.try_for_each(|attribute| attribute.map(drop))?;
                    }
                    if is_empty {
                        tokens.close(&mut open, end, end);
                    }
                }
                Event::End(_) => tokens.close(&mut open, start, end),
                Event::Text(_) | Event::GeneralRef(_) => match tokens.list.last_mut() {
                    Some(last) if last.kind == Kind::Text => last.end = token.end,
                    _ => {
                        token.kind = Kind::Text;
                        tokens.list.push(token);
                    }
                },
                Event::CData(_) => {
                    token.kind = Kind::Verbatim;
                    tokens.list.push(token);
                }
                Event::Eof if open.is_empty() => return Ok(()),
                Event::Eof => return Err(fail("the document ends too early".to_owned())),
                Event::Decl(_) | Event::DocType(_) | Event::PI(_) | Event::Comment(_) => {
                    tokens.list.push(token);
                }
            }
        }
    }

    /// Adds the end of the innermost open element.
    fn close(&mut self, open: &mut Vec<OpenElement<'t>>, start: usize, end: usize) {
        // The parser refuses an end without a start.
        let Some(element) = open.pop() else { return };
        let partner = element.token;
        self.list[partner].partner = self.list.len() as u32;
        self.list.push(Token {
            kind: Kind::End,
            start: start as u32,
            end: end as u32,
            partner: partner as u32,
            ..self.list[partner]
        });
        let after = self.list.len() as u32;
        for (prefix, outside) in element.declared {
            self.prefixes
                .entry(prefix)
                .or_default()
                .push((after, outside));
        }
    }

    /// Notes the prefixes that the next token declares, and returns those that change their
    /// meaning, with the former one. `tag` is without the angle brackets and has a name of
    /// the length `name`.
    fn declare(
        &mut self,
        tag: &'t str,
        name: usize,
        symbols: &mut Symbols,
    ) -> std::result::Result<Vec<(&'t str, Option<Namespace>)>, String> {
        let mut declared = Vec::new();
        for attribute in attributes(tag, name) {
            let attribute = attribute?;
            let prefix = match split(str::from_utf8(attribute.key.0).map_err(message)?) {
                ("", "xmlns") => "",
                ("xmlns", prefix) => prefix,
                _ => continue,
            };
            let uri = attribute.normalized_value(XmlVersion::Implicit1_0);
            let namespace = Some(symbols.namespace(&uri.map_err(message)?));
            let meanings = self.prefixes.entry(prefix).or_default();
            let outside = meanings.last().and_then(|&(_, meaning)| meaning);
            if namespace != outside {
                meanings.push((self.list.len() as u32, namespace));
                declared.push((prefix, outside));
            }
        }
        Ok(declared)
    }

    /// What a prefix means at a token. No namespace is needed to go without one.
    fn meaning(&self, token: usize, prefix: &str) -> Option<Namespace> {
        let meanings = self.prefixes.get(prefix).map_or(&[][..], Vec::as_slice);
        let next = meanings.partition_point(|&(from, _)| from as usize <= token);
        let meaning = next.checked_sub(1).and_then(|last| meanings[last].1);
        meaning.or_else(|| prefix.is_empty().then_some(Namespace::NONE))
    }

    /// The start of the element at a byte of the text.
    pub fn element_at(&self, start: usize) -> Option<usize> {
        let before = |token: &Token| (token.start as usize) < start;
        let first = self.list.partition_point(before);
        // The end of an empty element right before it is at the same place.
        let mut here =
            (first..self.list.len()).take_while(|&token| self.span(token).start == start);
        here.find(|&token| self.kind(token) == Kind::Start)
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn kind(&self, token: usize) -> Kind {
        self.list[token].kind
    }

    /// Where the token is in the text of the part.
    pub fn span(&self, token: usize) -> Range<usize> {
        let token = self.list[token];
        token.start as usize..token.end as usize
    }

    /// The text of the part.
    pub fn text(&self) -> &'t str {
        self.text
    }

    /// Where the tokens in a range, which is not empty, are in the text of the part.
    pub fn bytes(&self, tokens: &Range<usize>) -> Range<usize> {
        self.span(tokens.start).start..self.span(tokens.end - 1).end
    }

    /// The text of the element that starts at `token`.
    pub fn element(&self, token: usize) -> &'t str {
        &self.text[self.span(token).start..self.span(self.partner(token)).end]
    }

    /// The end of the element that starts at `token`.
    pub fn partner(&self, token: usize) -> usize {
        self.list[token].partner as usize
    }

    /// Which namespaces are declared at a token. Prefixes mean the same at tokens with equal
    /// numbers.
    pub fn scope(&self, token: usize) -> u32 {
        self.list[token].scope
    }

    /// The same around the element that starts or ends at `token`.
    pub fn scope_around(&self, token: usize) -> u32 {
        let number = self.scope(token);
        let scope = &self.scopes[number as usize];
        let start = scope.start as usize;
        match start == token || start == self.partner(token) {
            true => scope.outside,
            false => number,
        }
    }

    /// Whether all prefixes known in the scope `outer` mean the same in `inner`.
    pub fn is_known_in(&self, outer: u32, mut inner: u32) -> bool {
        // An element has a higher number than those around it.
        while inner > outer {
            let scope = &self.scopes[inner as usize];
            if scope.is_different {
                return false;
            }
            inner = scope.outside;
        }
        inner == outer
    }

    /// A prefix with its colon that attributes in `namespace` can have at a token.
    pub fn prefix_for(&self, token: usize, namespace: Namespace) -> Option<String> {
        let prefixes = self.prefixes.keys().filter(|prefix| !prefix.is_empty());
        let known = prefixes.filter(|prefix| self.meaning(token, prefix) == Some(namespace));
        known.min().map(|prefix| format!("{prefix}:"))
    }

    pub fn declares(&self, token: usize, prefix: &str) -> bool {
        self.meaning(token, prefix).is_some()
    }

    /// The name of an element with its prefix, empty for other tokens.
    pub fn full_name(&self, token: usize) -> &'t str {
        let found = self.list[token];
        let start = match found.kind {
            Kind::Start => found.start as usize + 1,
            Kind::End => self.list[found.partner as usize].start as usize + 1,
            _ => return "",
        };
        &self.text[start..start + usize::from(found.name)]
    }

    /// The name of an element without its prefix, empty for other tokens.
    pub fn local(&self, token: usize) -> &'t str {
        &self.full_name(token)[usize::from(self.list[token].prefix)..]
    }

    pub fn prefix(&self, token: usize) -> &'t str {
        split(self.full_name(token)).0
    }

    pub fn prefix_with_colon(&self, token: usize) -> &'t str {
        &self.full_name(token)[..usize::from(self.list[token].prefix)]
    }

    pub fn namespace(&self, token: usize) -> Namespace {
        self.list[token].namespace
    }

    pub fn is_in(&self, token: usize, kind: Kind, namespace: Namespace) -> bool {
        self.kind(token) == kind && self.namespace(token) == namespace
    }

    /// Whether `token` starts an element called `local` in any namespace.
    pub fn starts(&self, token: usize, local: &str) -> bool {
        self.kind(token) == Kind::Start && self.local(token) == local
    }

    /// Whether `token` ends an element called `local` in any namespace.
    pub fn ends(&self, token: usize, local: &str) -> bool {
        self.kind(token) == Kind::End && self.local(token) == local
    }

    /// Whether `token` ends an element with the name of the one that starts at `start`.
    pub fn ends_like(&self, token: usize, start: usize) -> bool {
        self.ends(token, self.local(start)) && self.namespace(token) == self.namespace(start)
    }

    /// The attributes of the element that starts at `token`.
    pub fn attributes(&self, token: usize) -> impl Iterator<Item = Result<Attribute<'t>>> {
        let span = self.span(token);
        let tag = &self.text[span.start + 1..span.end - 1];
        let attributes = attributes(tag, usize::from(self.list[token].name));
        attributes.filter_map(move |attribute| {
            let attribute = attribute.and_then(|attribute| {
                let (prefix, local) = split(str::from_utf8(attribute.key.0).map_err(message)?);
                if prefix == "xmlns" || (prefix, local) == ("", "xmlns") {
                    return Ok(None);
                }
                // Without a prefix, an attribute is in no namespace.
                let namespace = match prefix {
                    "" => Namespace::NONE,
                    _ => self
                        .meaning(token, prefix)
                        .ok_or_else(|| format!("the prefix of {prefix}:{local} is unknown"))?,
                };
                let value = attribute.normalized_value(XmlVersion::Implicit1_0);
                // The parser returns a slice of the tag.
                let start = attribute.value.as_ptr() as usize - self.text.as_ptr() as usize;
                Ok(Some(Attribute {
                    namespace,
                    prefix,
                    local,
                    value: value.map_err(message)?,
                    span: start..start + attribute.value.len(),
                }))
            });
            attribute
                .map_err(|error| (self.span(token).start, error))
                .transpose()
        })
    }

    /// Whether the attributes of a tag are surely right. This is a lot faster than reading them,
    /// and nearly all are written like this.
    fn has_plain_attributes(&self, token: usize) -> bool {
        let span = self.span(token);
        let tag = &self.text.as_bytes()[span.start + 1..span.end - 1];
        let byte = |at: usize| tag.get(at).copied().unwrap_or(b'/');
        let element = self.prefix(token).as_bytes();
        let mut names = [&[][..]; 12];
        let mut number = 0;
        let mut at = usize::from(self.list[token].name);
        loop {
            let after_last = at;
            while byte(at).is_ascii_whitespace() {
                at += 1;
            }
            if at + 1 >= tag.len() && byte(at) == b'/' {
                return true;
            }
            let start = at;
            let mut prefix = None;
            loop {
                match byte(at) {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-' => {}
                    b':' if prefix.is_none() => prefix = Some(&tag[start..at]),
                    _ => break,
                }
                at += 1;
            }
            let name = &tag[start..at];
            let quote = byte(at + 1);
            let is_right = start > after_last && byte(at) == b'=' && matches!(quote, b'"' | b'\'');
            if !is_right
                || name.is_empty()
                || number == names.len()
                || names[..number].contains(&name)
            {
                return false;
            }
            if let Some(prefix) = prefix.filter(|prefix| *prefix != element) {
                let prefix = str::from_utf8(prefix).unwrap_or_default();
                let is_known = prefix == "xmlns" || self.meaning(token, prefix).is_some();
                if prefix.is_empty() || !is_known {
                    return false;
                }
            }
            names[number] = name;
            number += 1;
            at += 2;
            while at < tag.len() && tag[at] != quote {
                if tag[at] == b'&' {
                    return false;
                }
                at += 1;
            }
            if at == tag.len() {
                return false;
            }
            at += 1;
        }
    }

    pub fn attribute(
        &self,
        token: usize,
        namespace: Namespace,
        local: &str,
    ) -> Result<Option<Cow<'t, str>>> {
        for attribute in self.attributes(token) {
            let attribute = attribute?;
            if attribute.namespace == namespace && attribute.local == local {
                return Ok(Some(attribute.value));
            }
        }
        Ok(None)
    }

    /// The characters a token stands for, empty if it is not text.
    pub fn characters(&self, token: usize) -> Result<Cow<'t, str>> {
        let span = self.span(token);
        let text = &self.text[span.clone()];
        let text = match self.kind(token) {
            Kind::Verbatim => &text["<![CDATA[".len()..text.len() - "]]>".len()],
            Kind::Text => text,
            _ => return Ok(Cow::Borrowed("")),
        };
        let text = match text.contains('\r') {
            true => Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n")),
            false => Cow::Borrowed(text),
        };
        if self.kind(token) == Kind::Verbatim || !text.contains('&') {
            return Ok(text);
        }
        match unescape(&text) {
            Ok(text) => Ok(Cow::Owned(text.into_owned())),
            Err(error) => Err((span.start, message(error))),
        }
    }

    /// Whether a token is text of nothing but whitespace.
    pub fn is_blank(&self, token: usize) -> bool {
        // Like Java's `trim`, which Okapi uses here.
        let is_blank = |byte| byte <= b' ';
        if !matches!(self.kind(token), Kind::Text | Kind::Verbatim) {
            return false;
        }
        match self.text[self.span(token)]
            .bytes()
            .find(|&byte| !is_blank(byte))
        {
            // Whitespace can be written as a reference, and a CDATA section has a start.
            Some(b'&' | b'<') => self
                .characters(token)
                .is_ok_and(|text| text.bytes().all(is_blank)),
            Some(_) => false,
            None => true,
        }
    }
}

/// The elements directly in another.
pub(crate) fn children(tokens: &Tokens<'_>, parent: usize) -> impl Iterator<Item = usize> {
    let end = tokens.partner(parent);
    let mut next = parent + 1;
    std::iter::from_fn(move || {
        while next < end {
            let token = next;
            if tokens.kind(token) == Kind::Start {
                next = tokens.partner(token) + 1;
                return Some(token);
            }
            next += 1;
        }
        None
    })
}

/// The attributes in a tag without its angle brackets, whose name has the length `name`.
fn attributes<'t>(
    tag: &'t str,
    name: usize,
) -> impl Iterator<Item = std::result::Result<XmlAttribute<'t>, String>> {
    let attributes = Attributes::new(tag.strip_suffix('/').unwrap_or(tag), name).enumerate();
    attributes.map(|(number, attribute)| match number {
        ..MAX_ATTRIBUTES => attribute.map_err(message),
        _ => Err(format!("a tag has more than {MAX_ATTRIBUTES} attributes")),
    })
}

/// The prefix and the rest of a name.
fn split(name: &str) -> (&str, &str) {
    name.split_once(':').unwrap_or(("", name))
}

/// Goes through tokens, some of which can be put back in front.
#[derive(Debug)]
pub(crate) struct Cursor {
    queue: VecDeque<usize>,
    rest: Range<usize>,
}

impl Cursor {
    pub fn new(rest: Range<usize>) -> Self {
        Self {
            queue: VecDeque::new(),
            rest,
        }
    }

    /// Goes through these tokens only.
    pub fn over(tokens: impl IntoIterator<Item = usize>) -> Self {
        Self {
            queue: tokens.into_iter().collect(),
            rest: 0..0,
        }
    }

    pub fn next(&mut self) -> Option<usize> {
        self.queue.pop_front().or_else(|| self.rest.next())
    }

    /// Goes on after `token`, which is ahead.
    pub fn skip_to(&mut self, token: usize) {
        while let Some(next) = self.queue.pop_front() {
            if next == token {
                return;
            }
        }
        let next = self.rest.end.min(token + 1);
        self.rest.start = self.rest.start.max(next);
    }

    /// Puts tokens before all others.
    pub fn put_first(&mut self, tokens: Vec<usize>) {
        for token in tokens.into_iter().rev() {
            self.queue.push_front(token);
        }
    }

    /// Puts tokens before those that were never put anywhere.
    pub fn put_back(&mut self, tokens: impl IntoIterator<Item = usize>) {
        self.queue.extend(tokens);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_have_to_be_right() {
        let read = |attributes: &str| {
            let text = format!("<a:b xmlns:a='u' xmlns:c='v'><a:d{attributes}/></a:b>");
            let tokens = Tokens::new(&text, &mut Symbols::default());
            tokens.map(|tokens| tokens.has_plain_attributes(1))
        };
        let many = |number: usize| -> String {
            let numbers = 0..number;
            numbers.map(|number| format!(" x{number}='1'")).collect()
        };
        let all = " x='<\"/' a:x=\"'\"\n c:x='' xml:x='>' xmlns:e='w' e:x=' '";
        for plain in ["", " ", " x='1' ", " x='\u{17c}'", all, &many(12)] {
            assert_eq!(read(plain), Ok(true), "{plain}");
        }
        for right in [" x = '1'", " x='&amp;'", " \u{17c}='1'", &many(13)] {
            assert_eq!(read(right), Ok(false), "{right}");
        }
        for wrong in [
            " x",
            " ='1'",
            " x=",
            " x='",
            " x=1",
            " x=1'1'",
            " x='1' x='2'",
            " e:x='1'",
            " x='&y;'",
            " /",
        ] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }
}
