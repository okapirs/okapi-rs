//! Okapi's HTML filter (`okf_html`).
//!
//! Text units, inline codes, their types and their numbers match the original, with
//! the same YAML configurations. It differs where the original loses data:
//!
//! - a merge changes translated text only, while Okapi also collapses whitespace,
//!   drops the spaces around paragraphs, quotes attributes and adds a `<meta>` tag;
//! - text with something untranslatable in the middle keeps its place. What is inside a
//!   translated text without being part of it, neither as text nor as a code, goes after
//!   it, or before the next code: a block if the configuration has `assumeWellformed`, a CDATA section if it does
//!   not have `inlineCdata`, and a declaration such as `<!ENTITY>`;
//! - characters that XML cannot carry become inline codes;
//! - a numeric reference without a semicolon counts at the end of the document too;
//! - leaving out what `exclude_by_default` excludes does not fail on stray end tags;
//! - the `<meta>` tag that Okapi inserts cannot end an unclosed quote before it;
//! - elements whose configuration has no `ruleTypes`, such as `<track>` by default,
//!   do not end in a crash.
//!
//! It can be a subfilter of another filter, but has none of its own.
//!
//! [`XmlStreamFilter`] is Okapi's `okf_xmlstream`, which reads XML by the same steps.

mod balance;
mod builder;
mod config;
mod elements;
mod embed;
mod encode;
mod entities;
mod extract;
mod names;
mod parser;
mod reference;
mod rules;
mod tag;
mod text;
mod xml;
mod yaml;

pub use config::{Config, XmlConfig};
pub use xml::{Subfilter, XmlStreamFilter};

use okapi_core::{Escaper, Event, Filter, FilterError, Output, Section, TextFragment, TextUnit};

use parser::{Parser, TagKind, Token};
use tag::StartTag;

#[derive(Debug, Clone)]
pub struct HtmlFilter {
    config: Config,
}

impl HtmlFilter {
    pub fn new(config: Config) -> Self {
        Self { config }
    }
}

impl Default for HtmlFilter {
    fn default() -> Self {
        Self::new(Config::html())
    }
}

impl Filter for HtmlFilter {
    fn id(&self) -> &'static str {
        "okf_html"
    }

    fn mime_type(&self) -> &'static str {
        "text/html"
    }

    fn declared_encoding(&self, document: &[u8]) -> Option<String> {
        declared_encoding(document)
    }

    fn extract<'a>(
        &self,
        input: &'a str,
        sink: &mut dyn FnMut(Event<'a>),
    ) -> Result<(), FilterError> {
        extract::extract(&self.config, Default::default(), None, input, sink)
    }

    fn extract_section<'a>(
        &self,
        section: Section,
        input: &'a str,
        sink: &mut dyn FnMut(Event<'a>),
    ) -> Result<(), FilterError> {
        extract::extract(&self.config, Default::default(), Some(section), input, sink)
    }

    fn encode(
        &self,
        input: &str,
        unit: &TextUnit<'_>,
        target: &TextFragment<'_>,
        output: &mut Output<'_>,
    ) {
        encode::encode(&self.config, input, unit, target, output);
    }

    fn escaper<'d>(&self, document: &'d str) -> Escaper<'d> {
        Box::new(encode::escaper(document))
    }
}

/// The encoding a document says it has, in an XML declaration or a `<meta>` tag near
/// its start.
pub(crate) fn declared_encoding(document: &[u8]) -> Option<String> {
    const HEADER: usize = 8192;
    let document = document.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(document);
    let header = String::from_utf8_lossy(&document[..document.len().min(HEADER)]);
    let mut parser = Parser::new(&header);
    while let Some(token) = parser.next() {
        let Token::Tag(tag) = token else { continue };
        let start_tag = StartTag::new(&header, tag, &parser.attributes);
        let is_xml = tag.kind == TagKind::Other && tag.name.eq_ignore_ascii_case("?xml");
        let declared = if is_xml && tag.start == 0 {
            start_tag.value("encoding").map(String::from)
        } else if tag.is_named("meta") {
            declared_by_meta(&start_tag)
        } else {
            None
        };
        if declared.is_some() {
            return declared;
        }
    }
    None
}

fn declared_by_meta(tag: &StartTag<'_, '_>) -> Option<String> {
    if let Some(charset) = tag.value("charset") {
        return Some(charset.into_owned());
    }
    let content_type = tag.value("http-equiv")?;
    if !content_type.eq_ignore_ascii_case("content-type") {
        return None;
    }
    charset(&tag.value("content")?)
}

/// The encoding in a content type such as `text/html; charset="utf-8"`.
fn charset(content_type: &str) -> Option<String> {
    let lowercase = content_type.to_ascii_lowercase();
    let value = lowercase.match_indices("charset").find_map(|(at, name)| {
        let rest = content_type[at + name.len()..].trim_start();
        rest.strip_prefix('=')
    })?;
    let value = value.trim_start();
    let charset = match value.chars().next()? {
        quote @ ('"' | '\'') => value[1..].split(quote).next()?.trim(),
        _ => value
            .split(|c: char| c == ';' || c.is_ascii_whitespace())
            .next()?,
    };
    (!charset.is_empty()).then(|| charset.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_in_content_types() {
        for (content_type, expected) in [
            ("text/html; charset=utf-8", Some("utf-8")),
            ("text/html;CHARSET = 'iso-8859-1' ; x", Some("iso-8859-1")),
            ("charset; charset=\"big5\"", Some("big5")),
            ("text/html; charset=a b", Some("a")),
            ("text/html; charset=", None),
            ("text/html", None),
        ] {
            assert_eq!(charset(content_type).as_deref(), expected, "{content_type}");
        }
    }
}
