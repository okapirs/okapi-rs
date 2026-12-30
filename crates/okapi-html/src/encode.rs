//! Writes translated text into HTML or XML.

use std::borrow::Cow;
use std::collections::HashSet;

use okapi_core::{CodeKind, Output, Part, Place, TextFragment, TextUnit};

use crate::config::{Config, Dialect, QuoteMode};
use crate::entities;
use crate::parser::{Parser, TagKind, Token, is_name, is_name_start};

pub fn encode(
    config: &Config,
    input: &str,
    unit: &TextUnit<'_>,
    target: &TextFragment<'_>,
    output: &mut Output<'_>,
) {
    let delimiter = match unit.place {
        // The span is the inside of the quotes.
        Place::Quoted => Some(input.as_bytes()[unit.span.start - 1]),
        Place::Unquoted => Some(b'"'),
        Place::Content | Place::Verbatim => None,
    };
    if unit.place == Place::Unquoted {
        output.push('"');
    }
    let mut encoder = Encoder {
        config,
        input,
        unit,
        references: None,
        delimiter,
        line_break: None,
        previous: '\0',
    };
    let mut verbatim = unit.place == Place::Verbatim;
    for part in target.parts() {
        match part {
            Part::Text(run) if verbatim => encoder.verbatim(run, output),
            Part::Text(run) => encoder.text(run, output),
            Part::Code(code) => {
                if code.code_type == "cdata" && code.kind != CodeKind::Placeholder {
                    verbatim = code.kind == CodeKind::Open;
                }
                encoder.previous = '\0';
                output.push_code(code);
            }
        }
    }
    if unit.place == Place::Unquoted {
        output.push('"');
    }
}

/// Writes characters that an encoding does not have, as character references. Those
/// mean nothing in a CDATA section, which has to be interrupted.
pub fn escaper(document: &str) -> impl FnMut(usize, char) -> String {
    let mut parser = Parser::new(document);
    let mut sections = std::iter::from_fn(move || {
        loop {
            match parser.next()? {
                Token::Tag(tag) if tag.kind == TagKind::Cdata => return Some(tag.span()),
                _ => {}
            }
        }
    })
    .peekable();
    move |at, c| {
        while sections.next_if(|section| section.end <= at).is_some() {}
        let reference = format!("&#{};", c as u32);
        match sections.peek() {
            Some(section) if section.contains(&at) => format!("]]>{reference}<![CDATA["),
            _ => reference,
        }
    }
}

struct Encoder<'e> {
    config: &'e Config,
    input: &'e str,
    unit: &'e TextUnit<'e>,
    /// Those in the text of the unit, once a translation needs them.
    references: Option<References<'e>>,
    /// The quote around the text.
    delimiter: Option<u8>,
    /// How the document ends lines, once it is known.
    line_break: Option<&'static str>,
    previous: char,
}

impl Encoder<'_> {
    fn text(&mut self, text: &str, output: &mut Output<'_>) {
        let config = self.config;
        let mut chars = text.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            if c == '\r' && matches!(chars.peek(), Some((_, '\n'))) {
                continue;
            }
            let previous = std::mem::replace(&mut self.previous, c);
            let quoted = self.delimiter.is_some_and(|quote| quote as char == c);
            match c {
                '<' => output.push_str("&lt;"),
                '>' if previous == ']' || config.escape_greater => output.push_str("&gt;"),
                '&' if !self.keeps(&text[at..]) => output.push_str("&amp;"),
                '"' if quoted || config.quote_mode != QuoteMode::Unescaped => {
                    output.push_str("&quot;");
                }
                '\'' if config.quote_mode == QuoteMode::All => output.push_str("&apos;"),
                '\'' if quoted || config.quote_mode == QuoteMode::NumericSingle => {
                    output.push_str("&#39;");
                }
                '\r' if config.dialect == Dialect::Xml => output.push_str("&#13;"),
                '\n' if config.escape_line_breaks => output.push_str("&#10;"),
                '\n' => output.push_str(self.line_break()),
                '\u{a0}' if config.escape_no_break_space => output.push_str("&#x00a0;"),
                _ if !c.is_ascii() && config.escape_characters.contains(c) => {
                    match entities::name(c) {
                        Some(name) => {
                            output.push('&');
                            output.push_str(name);
                            output.push(';');
                        }
                        None => output.push(c),
                    }
                }
                _ => output.push(c),
            }
        }
    }

    /// Whether the ampersand that `text` begins with is written as it is.
    fn keeps(&mut self, text: &str) -> bool {
        let config = self.config;
        // References in attributes are decoded in any case.
        let preserve = config.preserve_references && self.delimiter.is_none();
        if config.keep_ampersands || config.dialect != Dialect::Xml {
            return config.keep_ampersands || preserve;
        }
        let (input, unit) = (self.input, self.unit);
        let references = || References::in_text(input, unit);
        reference(text).is_some_and(|name| {
            let references = self.references.get_or_insert_with(references);
            references.is_defined(name) || (preserve && references.is_valid(name))
        })
    }

    /// Text of a CDATA section, where only the end of the section is special.
    fn verbatim(&mut self, text: &str, output: &mut Output<'_>) {
        for (i, line) in text.replace("\r\n", "\n").split('\n').enumerate() {
            if i > 0 {
                output.push_str(self.line_break());
            }
            output.push_str(&split_section_ends(line));
        }
    }

    fn line_break(&mut self) -> &'static str {
        let input = self.input;
        self.line_break.get_or_insert_with(|| line_break(input))
    }
}

/// The name in the reference that `text` begins with.
pub fn reference(text: &str) -> Option<&str> {
    let text = text.strip_prefix('&')?;
    let start = usize::from(text.starts_with('#'));
    if start == 0 && !text.starts_with(is_name_start) {
        return None;
    }
    let end = start + text[start..].find(|c| !is_name(c))?;
    text[end..].starts_with(';').then_some(&text[..end])
}

/// The references in a part of an XML document. A translation can have them as well.
#[derive(Default)]
pub struct References<'a>(HashSet<&'a str>);

impl<'a> References<'a> {
    /// Adds those in a part of the document that has some, unlike a comment.
    pub fn add(&mut self, source: &'a str) {
        let found = memchr::memchr_iter(b'&', source.as_bytes());
        self.0
            .extend(found.filter_map(|at| reference(&source[at..])));
    }

    /// Those between the codes of a unit.
    fn in_text(input: &'a str, unit: &TextUnit<'_>) -> Self {
        let mut references = Self::default();
        let codes = unit.source.codes.iter();
        let codes = codes.filter_map(|code| Some((code.span.clone()?, Some(code))));
        let foreign = unit.foreign.iter().map(|span| (span.clone(), None));
        let mut others: Vec<_> = codes.chain(foreign).collect();
        others.sort_by_key(|(span, _)| span.start);
        let mut start = unit.span.start;
        let mut in_section = false;
        for (span, code) in others {
            if start < span.start && !in_section {
                references.add(&input[start..span.start]);
            }
            start = start.max(span.end);
            if let Some(code) = code
                && code.code_type == "cdata"
            {
                in_section = code.kind == CodeKind::Open;
            }
        }
        if start < unit.span.end && !in_section {
            references.add(&input[start..unit.span.end]);
        }
        references
    }

    /// Whether it is an entity that the document defines itself. Such a reference is text
    /// for the translator, but has to stay a reference.
    pub fn is_defined(&self, name: &str) -> bool {
        !name.starts_with('#') && entities::character(name).is_none() && self.0.contains(name)
    }

    /// Whether the document can have it without a definition that nobody has seen.
    pub fn is_valid(&self, name: &str) -> bool {
        is_predefined(name) || (!name.starts_with('#') && self.0.contains(name))
    }
}

/// Whether XML itself knows a reference.
fn is_predefined(name: &str) -> bool {
    let Some(number) = name.strip_prefix('#') else {
        return matches!(name, "amp" | "lt" | "gt" | "quot" | "apos");
    };
    let (digits, radix) = match number.strip_prefix('x') {
        Some(digits) => (digits, 16),
        None => (number, 10),
    };
    let is_allowed = |c| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{fffd}' | '\u{10000}'..);
    digits.chars().all(|c| c.is_digit(radix))
        && u32::from_str_radix(digits, radix)
            .ok()
            .and_then(char::from_u32)
            .is_some_and(is_allowed)
}

/// Text for a CDATA section, which cannot contain what ends it.
pub fn split_section_ends(text: &str) -> Cow<'_, str> {
    match text.contains("]]>") {
        true => Cow::Owned(text.replace("]]>", "]]]]><![CDATA[>")),
        false => Cow::Borrowed(text),
    }
}

/// How a document ends its lines. Looks at its start only, as this can be asked for each
/// of its units.
pub fn line_break(document: &str) -> &'static str {
    const START: usize = 1 << 16;
    let start = &document.as_bytes()[..document.len().min(START)];
    let end = memchr::memchr(b'\n', start).unwrap_or_default();
    match start[..end].ends_with(b"\r") {
        true => "\r\n",
        false => "\n",
    }
}
