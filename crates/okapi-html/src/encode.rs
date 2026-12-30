//! Writes translated text into HTML or XML.

use std::borrow::Cow;
use std::collections::HashSet;

use okapi_core::{Code, CodeKind, FOUND_CODE_TYPE, Output, Part, Place, TextFragment, TextUnit};

use crate::config::{Config, Dialect, QuoteMode};
use crate::entities;
use crate::parser::{Parser, TagKind, Token, is_xml_name, is_xml_name_start};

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
        tail: Tail::default(),
    };
    let mut sections = Sections::new(config, input, unit);
    for part in target.parts() {
        match part {
            Part::Text(run) if unit.place == Place::Verbatim || sections.depth > 0 => {
                encoder.verbatim(run, output);
            }
            Part::Text(run) => encoder.text(run, output),
            Part::Code(code) => sections.push_code(code, &mut encoder.tail, output),
        }
    }
    if unit.place == Place::Unquoted {
        output.push('"');
    }
}

pub const SECTION_START: &str = "<![CDATA[";
pub const SECTION_END: &str = "]]>";
/// Between what would end a section together.
const SECTION_BREAK: &str = "]]><![CDATA[";
/// The same outside a section.
const NO_SECTION: &str = "<![CDATA[]]>";

/// The last characters that are written. Together with what follows they could be the end of
/// a CDATA section, which text cannot have either.
#[derive(Default)]
struct Tail([char; 2]);

impl Tail {
    fn push(&mut self, text: &str) {
        let mut last = text.chars().rev();
        if let Some(c) = last.next() {
            self.0 = [last.next().unwrap_or(self.0[1]), c];
        }
    }

    fn ends_section_with(&self, next: &str) -> bool {
        (self.0 == [']'; 2] && next.starts_with('>'))
            || (self.0[1] == ']' && next.starts_with("]>"))
    }
}

/// Follows a translation into CDATA sections and out of them.
struct Sections<'e> {
    input: &'e str,
    /// Where codes begin that the source has inside a section, in order.
    inside: Vec<usize>,
    /// How many sections the text is in, as a translation can put one into another.
    depth: usize,
    place: Place,
    /// Whether text cannot have the end of a section.
    is_strict: bool,
}

impl<'e> Sections<'e> {
    fn new(config: &Config, input: &'e str, unit: &TextUnit<'_>) -> Self {
        let mut inside = Vec::new();
        let mut in_section = false;
        for code in &unit.source.codes {
            if let (true, Some(span)) = (in_section, &code.span) {
                inside.push(span.start);
            }
            in_section = in_section_after(input, code, in_section);
        }
        inside.sort_unstable();
        Self {
            input,
            inside,
            depth: 0,
            place: unit.place,
            is_strict: config.dialect == Dialect::Xml,
        }
    }

    /// Writes a code so that it means the same as in the source. A section that it cannot be
    /// in is interrupted.
    fn push_code(&mut self, code: &Code<'_>, tail: &mut Tail, output: &mut Output<'_>) {
        let is_open = self.depth > 0;
        if is_section_limit(code) {
            if code.kind == CodeKind::Open {
                self.depth += 1;
                output.push_str(if is_open { SECTION_END } else { "" });
                output.push_code(code);
            } else if is_open {
                self.depth -= 1;
                output.push_code(code);
                output.push_str(if self.depth > 0 { SECTION_START } else { "" });
            }
            *tail = Tail::default();
            return;
        }
        let Some(span) = &code.span else {
            tail.push(&code.data);
            return output.push_code(code);
        };
        let written = &self.input[span.clone()];
        let starts_inside = self.inside.binary_search(&span.start).is_ok();
        let is_separated = match (is_open, starts_inside) {
            (true, false) => {
                output.push_str(SECTION_END);
                true
            }
            (false, true) => {
                output.push_str(SECTION_START);
                true
            }
            _ => false,
        };
        if !is_separated && tail.ends_section_with(written) {
            match self.place {
                _ if is_open => output.push_str(SECTION_BREAK),
                Place::Verbatim => output.push_str(SECTION_BREAK),
                Place::Content if self.is_strict => output.push_str(NO_SECTION),
                _ => {}
            }
        }
        output.push_code(code);
        tail.push(written);
        // What the code finder matches can have a whole section, or only one end of it.
        let ends_inside = in_section_after(self.input, code, starts_inside);
        match (starts_inside, ends_inside) {
            (false, true) => self.depth = self.depth.max(1),
            (true, false) => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
        if ends_inside != (self.depth > 0) {
            output.push_str(if ends_inside {
                SECTION_END
            } else {
                SECTION_START
            });
            *tail = Tail::default();
        }
    }
}

/// Whether a code is the start or the end of a CDATA section. An element can have the same
/// type.
pub fn is_section_limit(code: &Code<'_>) -> bool {
    code.code_type == "cdata"
        && match code.kind {
            CodeKind::Open => code.data.starts_with("<!["),
            CodeKind::Close => code.data == SECTION_END,
            CodeKind::Placeholder => false,
        }
}

/// Whether what follows `code` in the document is in a CDATA section.
fn in_section_after(input: &str, code: &Code<'_>, mut in_section: bool) -> bool {
    if is_section_limit(code) {
        return code.kind == CodeKind::Open;
    }
    if let Some(span) = &code.span
        && code.code_type == FOUND_CODE_TYPE
    {
        let mut rest = &input[span.clone()];
        while let Some(after) = after_limit(rest, in_section) {
            rest = after;
            in_section = !in_section;
        }
    }
    in_section
}

/// What follows the end of a CDATA section, if the text is in one, or else the start of the next.
fn after_limit(mut text: &str, in_section: bool) -> Option<&str> {
    let after = |text: &str, limit: &str| text.find(limit).map(|at| at + limit.len());
    if in_section {
        return Some(&text[after(text, SECTION_END)?..]);
    }
    loop {
        text = &text[text.find('<')?..];
        if let Some(section) = text.strip_prefix(SECTION_START) {
            return Some(section);
        }
        // What looks like a section in one of these is none.
        text = if text.starts_with("<!--") {
            &text[after(text, "-->")?..]
        } else if text.starts_with("<?") {
            &text[after(text, "?>")?..]
        } else {
            &text[1..]
        };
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
    tail: Tail,
}

impl Encoder<'_> {
    fn text(&mut self, text: &str, output: &mut Output<'_>) {
        let config = self.config;
        let mut previous = self.tail.0[1];
        self.tail.push(text);
        let mut chars = text.char_indices().peekable();
        while let Some((at, c)) = chars.next() {
            if c == '\r' && matches!(chars.peek(), Some((_, '\n'))) {
                continue;
            }
            let previous = std::mem::replace(&mut previous, c);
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
        if self.tail.ends_section_with(text) {
            output.push_str(SECTION_BREAK);
        }
        self.tail.push(text);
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
    let (start, radix) = match text.strip_prefix('#') {
        Some(number) if number.starts_with('x') => (2, 16),
        Some(_) => (1, 10),
        None => (0, 0),
    };
    let end = match radix {
        0 if !text.starts_with(is_xml_name_start) => return None,
        0 => text.find(|c| !is_xml_name(c))?,
        _ => start + text[start..].find(|c: char| !c.is_digit(radix))?,
    };
    (end > start && text[end..].starts_with(';')).then_some(&text[..end])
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
            if let Some(code) = code {
                in_section = in_section_after(input, code, in_section);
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

pub fn is_xml_character(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{fffd}' | '\u{10000}'..)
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
    digits.chars().all(|c| c.is_digit(radix))
        && u32::from_str_radix(digits, radix)
            .ok()
            .and_then(char::from_u32)
            .is_some_and(is_xml_character)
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
