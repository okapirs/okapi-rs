use std::fmt;
use std::sync::Arc;

use okapi_core::{
    Embedding, Escaper, Event, Filter, FilterError, Output, Place, Replacement, Section, Site,
    TextFragment, TextUnit,
};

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
///   and after the text there. Okapi can write `-ERR:REF-NOT-FOUND-` or nothing. If such a
///   text has an end of an element without the start or the other way round, its codes have
///   to stay in order as well, or the merge reports
///   [`MisplacedCodes`](okapi_core::IssueKind::MisplacedCodes);
/// - tags in a text that a subfilter reads stay tags, and those written with references
///   stay text. Okapi escapes them all;
/// - the subfilter sees such a tag as it is in the document, with a mark such as `[#$tu2]`
///   for each attribute that is a unit of its own. If one of its attributes is an
///   identifier or a language, Okapi leaves only `[#$dp1]` of the tag, as a part of the text;
/// - with subfilters for both text and CDATA sections, their documents are counted together,
///   as Okapi can give two units one identifier.
///
/// If the document is well-formed, it still is after a merge, unless a translation loses or
/// moves a code with only one of the tags of an element. That can be
///
/// - a tag of an inline element that begins in one unit and ends in another. The merge
///   reports [`MisplacedCodes`](okapi_core::IssueKind::MisplacedCodes) if it moves;
/// - a match of the code finder, or a part of an inline element that is not to be translated.
///   Such an element can become several codes, as when it has CDATA sections or attributes
///   that are translated. They look like any others, so the merge does not report that they
///   were moved.
///
/// A subfilter sees no difference between a reference `&name;` to an entity of the document
/// and the text `&amp;name;`. If the source of a text has the reference, a merge writes both
/// as references.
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
    ) -> Vec<Replacement> {
        embed::replace(&self.config.rules, input, site, content, edits)
    }
}

impl Filter for XmlStreamFilter {
    fn id(&self) -> &'static str {
        "okf_xmlstream"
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

    fn escaper<'d>(&self, document: &'d str) -> Escaper<'d> {
        Box::new(encode::escaper(document))
    }
}
