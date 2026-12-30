use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use okapi_core::{
    Checker, Embedding, Escaper, Event, Filter, FilterError, Output, Place, Replacement, Section,
    Site, TextFragment, TextUnit,
};

use crate::balance;
use crate::config::XmlConfig;
use crate::embed;
use crate::extract::{self, Subfilters};
use crate::{declared_encoding, encode};

/// A filter for documents inside others.
pub type Subfilter = Arc<dyn Filter + Send + Sync>;

/// Okapi's XML stream filter (`okf_xmlstream`), for XML with rules by the name of an element
/// or attribute, such as DITA.
///
/// It reads any XML, and does not check that it is well-formed. Text units, codes and
/// numbers match the original with the same YAML configurations. As with
/// [`HtmlFilter`](crate::HtmlFilter), a merge changes translated text only. Besides:
///
/// - `&name;` for an entity that the document defines stays a reference, also in a text
///   that a subfilter reads. Okapi writes `&amp;name;`;
/// - with `preserve_character_entities`, a merge does not escape the references again. An
///   ampersand that does not begin one is escaped;
/// - a unit or group inside a translated text stays in the document, between the same codes
///   and after the text there. Okapi can write `-ERR:REF-NOT-FOUND-` or nothing. If the
///   translation has other codes, it goes after the text;
/// - codes that move into a CDATA section or out of one stay what they are, so the section is
///   interrupted;
/// - tags in a text that a subfilter reads stay tags, and those written with references
///   stay text. Okapi escapes them all. If a quote in such a tag ends the attribute of the HTML
///   that it is in, a translation of the text there is left out;
/// - the subfilter sees such a tag as it is in the document, with a mark such as `[#$tu2]`
///   for each attribute that is a unit of its own. If one of its attributes is an
///   identifier or a language, Okapi leaves only `[#$dp1]` of the tag, as a part of the text.
///   A tag with four or more marks is text in Okapi as well, and a code here;
/// - with subfilters for both text and CDATA sections, their documents are counted together,
///   as Okapi can give two units one identifier;
/// - names of elements, attributes and entities can have all characters that XML allows. The
///   parser that Okapi uses does not know a few, such as `·`, and takes such tags for text.
///
/// If the document is well-formed, it still is after a merge, whatever the translation does
/// with its codes. If it loses or moves one so that elements would cross or lack a tag, all
/// codes are written after the text, and the merge reports
/// [`MisplacedCodes`](okapi_core::IssueKind::MisplacedCodes). The same goes for any other
/// change to the codes of a text if one of them has only a part of an element, such as the
/// start of one that ends in a unit inside the text. A text for a subfilter that cannot be
/// changed without that stays as it is, with
/// [`NotWritten`](okapi_core::IssueKind::NotWritten).
///
/// Like the original, the filter can find text where a document cannot have another, such as
/// in a document type with brackets in a comment. So a merge reads its whole result, and that
/// of a document inside another. If the original is well-formed, but the result is not or has
/// another document type, it leaves out the translations at fault and those of units inside
/// their texts, with `NotWritten`.
///
/// If the root element itself is in a text, a translation cannot have anything outside it. So
/// its tags, and what is before or after them, stay where they are. Characters that XML does
/// not have are left out, with [`LostCharacters`](okapi_core::IssueKind::LostCharacters).
///
/// The XLIFF shows a reference `&name;` to an entity of the document and the text
/// `&amp;name;` in the same way. If the source of a text has the reference, a merge writes
/// both as references.
///
/// Another filter can read CDATA sections, or texts and attributes, see
/// [`XmlStreamFilter::with_subfilters`].
#[derive(Clone)]
pub struct XmlStreamFilter {
    config: XmlConfig,
    cdata: Option<Subfilter>,
    text: Option<Subfilter>,
}

impl XmlStreamFilter {
    const ID: &'static str = "okf_xmlstream";

    /// Fails if the configuration names a subfilter.
    pub fn new(config: XmlConfig) -> Result<Self, FilterError> {
        Self::with_subfilters(config, |name| {
            let message = format!("the subfilter {name} was not given");
            Err(FilterError::Unsupported(message))
        })
    }

    /// A filter with the subfilters that the configuration names. `find` has to return them,
    /// as this crate does not know other filters.
    pub fn with_subfilters<E: From<FilterError>>(
        config: XmlConfig,
        mut find: impl FnMut(&str) -> Result<Subfilter, E>,
    ) -> Result<Self, E> {
        let mut find = |name: &Option<String>| -> Result<_, E> {
            let Some(name) = name else { return Ok(None) };
            let filter = find(name)?;
            if filter.embedding().is_some() {
                let message = format!("the subfilter {name}, which has one of its own");
                return Err(FilterError::Unsupported(message).into());
            }
            Ok(Some(filter))
        };
        Ok(Self {
            cdata: find(&config.cdata_subfilter)?,
            text: find(&config.text_subfilter)?,
            config,
        })
    }

    fn subfilters(&self) -> Subfilters<'_> {
        fn plain(filter: &Option<Subfilter>) -> Option<&dyn Filter> {
            filter.as_deref().map(|filter| filter as &dyn Filter)
        }
        Subfilters {
            cdata: plain(&self.cdata),
            text: plain(&self.text),
        }
    }
}

impl fmt::Debug for XmlStreamFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("XmlStreamFilter")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Embedding for XmlStreamFilter {
    fn filter(&self, place: Place) -> &dyn Filter {
        let Subfilters { cdata, text } = self.subfilters();
        let filter = match place {
            Place::Verbatim => cdata,
            Place::Content | Place::Quoted | Place::Unquoted => text,
        };
        filter.unwrap_or(self)
    }

    fn replace(
        &self,
        input: &str,
        site: &Site,
        content: &str,
        edits: &[Replacement],
    ) -> (Vec<Replacement>, Vec<Range<usize>>) {
        let is_for_xml = self.filter(site.place).id() == Self::ID;
        embed::replace(&self.config.rules, input, site, content, is_for_xml, edits)
    }
}

impl Filter for XmlStreamFilter {
    fn id(&self) -> &'static str {
        Self::ID
    }

    fn mime_type(&self) -> &'static str {
        "text/xml"
    }

    fn declared_encoding(&self, document: &[u8]) -> Option<String> {
        declared_encoding(document)
    }

    fn extract<'a>(
        &self,
        input: &'a str,
        sink: &mut dyn FnMut(Event<'a>),
    ) -> Result<(), FilterError> {
        extract::extract(&self.config.rules, self.subfilters(), None, input, sink)
    }

    /// Without subfilters only, see [`XmlStreamFilter::with_subfilters`].
    fn extract_section<'a>(
        &self,
        section: Section,
        input: &'a str,
        sink: &mut dyn FnMut(Event<'a>),
    ) -> Result<(), FilterError> {
        if self.embedding().is_some() {
            let message = "a subfilter with one of its own".to_owned();
            return Err(FilterError::Unsupported(message));
        }
        let none = Subfilters::default();
        extract::extract(&self.config.rules, none, Some(section), input, sink)
    }

    fn embedding(&self) -> Option<&dyn Embedding> {
        let has_any = self.cdata.is_some() || self.text.is_some();
        has_any.then_some(self as &dyn Embedding)
    }

    fn encode(
        &self,
        input: &str,
        unit: &TextUnit<'_>,
        target: &TextFragment<'_>,
        output: &mut Output<'_>,
    ) {
        encode::encode(&self.config.rules, input, unit, target, output);
    }

    fn characters(&self) -> Option<fn(char) -> bool> {
        Some(encode::is_xml_character)
    }

    fn checker<'d>(&self, original: &'d str) -> Option<Checker<'d>> {
        Some(Box::new(balance::checker(original)))
    }

    fn escaper<'d>(&self, document: &'d str) -> Escaper<'d> {
        Box::new(encode::escaper(document))
    }
}
