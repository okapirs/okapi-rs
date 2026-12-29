//! Writes translated text into HTML.

use okapi_core::{CodeKind, Output, Part, Place, TextFragment, TextUnit};

use crate::config::{Config, QuoteMode};
use crate::entities;
use crate::parser::{Parser, TagKind, Token};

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
    /// The quote around the text.
    delimiter: Option<u8>,
    /// How the document ends lines, once it is known.
    line_break: Option<&'static str>,
    previous: char,
}

impl Encoder<'_> {
    fn text(&mut self, text: &str, output: &mut Output<'_>) {
        let config = self.config;
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\r' && chars.peek() == Some(&'\n') {
                continue;
            }
            let previous = std::mem::replace(&mut self.previous, c);
            let quoted = self.delimiter.is_some_and(|quote| quote as char == c);
            match c {
                '<' => output.push_str("&lt;"),
                '>' if previous == ']' => output.push_str("&gt;"),
                // References in attributes are decoded in any case.
                '&' if !config.keep_ampersands
                    && (!config.preserve_references || self.delimiter.is_some()) =>
                {
                    output.push_str("&amp;");
                }
                '"' if quoted || config.quote_mode != QuoteMode::Unescaped => {
                    output.push_str("&quot;");
                }
                '\'' if config.quote_mode == QuoteMode::All => output.push_str("&apos;"),
                '\'' if quoted || config.quote_mode == QuoteMode::NumericSingle => {
                    output.push_str("&#39;");
                }
                '\n' => output.push_str(self.line_break()),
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

    /// Text of a CDATA section, where only the end of the section is special.
    fn verbatim(&mut self, text: &str, output: &mut Output<'_>) {
        for (i, line) in text.replace("\r\n", "\n").split('\n').enumerate() {
            if i > 0 {
                output.push_str(self.line_break());
            }
            output.push_str(&line.replace("]]>", "]]]]><![CDATA[>"));
        }
    }

    fn line_break(&mut self) -> &'static str {
        let input = self.input;
        self.line_break.get_or_insert_with(|| {
            let end = input.find('\n').unwrap_or_default();
            match input[..end].ends_with('\r') {
                true => "\r\n",
                false => "\n",
            }
        })
    }
}
